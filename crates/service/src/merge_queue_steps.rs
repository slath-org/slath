// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the [merge queue](crate::merge_queue) does with its entries: it
//! builds the commits that would land, has them tested, and lands them.
//!
//! One job takes the queue of a branch as far as it gets, whatever has
//! happened. It can run twice, also at the same time: each step holds for
//! only one of them.

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_db::merge_queue::{self as db, Candidate, Entry, NewCandidate};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use uuid::Uuid;

use crate::error::{Result, ServiceError};
use crate::merge::MergeInput;
use crate::merge_queue::Left;
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services, ci_queue_runs, conflicts};

/// More than a full queue needs. The rest is for the next job.
const MAX_STEPS: usize = 100;

/// A result that was built, and tested, before it lands.
#[derive(Debug, Clone)]
pub(crate) struct Built {
    candidate: Uuid,
    /// The target's head that it was built on.
    base: ObjectId,
    result: ObjectId,
    /// The rest of the stack, if only a part of it lands and the rest had
    /// to be written anew.
    pub rest: Option<ObjectId>,
    /// The signed commits that a rebase wrote anew: (original, new).
    pub signatures: Vec<(String, String)>,
}

/// What a candidate keeps of [`Built`] beside its commits.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    signatures: Vec<(String, String)>,
}

impl Built {
    fn of(c: &Candidate) -> Result<Self> {
        let kept: Kept = serde_json::from_value(c.built.clone()).map_err(ServiceError::internal)?;
        Ok(Self {
            candidate: c.id,
            base: oid(&c.base_oid)?,
            result: oid(&c.commit_oid)?,
            rest: kept.rest.as_deref().map(oid).transpose()?,
            signatures: kept.signatures,
        })
    }

    /// The result, if the target of `m` is still where it was built on.
    pub(crate) fn on(&self, target: &ObjectId, m: &MergeRequest) -> Result<&ObjectId> {
        if self.base == *target {
            return Ok(&self.result);
        }
        Err(conflicts::ref_moved(
            &format!("refs/heads/{}", m.target_branch),
            "The target branch moved.",
        ))
    }

    /// Notes in the transaction of the merge that it came from the queue.
    pub(crate) async fn landed(
        &self,
        tx: &mut sqlx::PgConnection,
        mr: MergeRequestId,
        detail: &mut serde_json::Value,
    ) -> Result<()> {
        db::take(&mut *tx, mr).await?;
        db::end_candidates(&mut *tx, &[self.candidate], "landed", None).await?;
        detail["queue"] = true.into();
        Ok(())
    }
}

fn oid(s: &str) -> Result<ObjectId> {
    ObjectId::parse(s).map_err(ServiceError::internal)
}

/// Whether an error is about the merge request, and not about the server,
/// and what it says.
fn refusal(e: ServiceError) -> Result<String> {
    match e {
        ServiceError::Conflict(c) => Ok(c.detail),
        ServiceError::Invalid(fields) => {
            let messages: Vec<String> = fields.into_iter().map(|f| f.message).collect();
            Ok(messages.join(" "))
        }
        ServiceError::Forbidden | ServiceError::NotFound | ServiceError::Blocked => {
            Ok("Whoever added it can't merge it anymore.".to_owned())
        }
        e => Err(e),
    }
}

/// What to do with the first entry of a queue.
enum Verdict {
    Lands,
    Waits,
    Leaves(Left),
}

/// What became of building a candidate.
enum Attempt {
    Built,
    /// It can't be merged into what's ahead of it, maybe for conflicts in
    /// these files.
    Refused(Left, Vec<String>),
}

impl Services {
    /// The `merge_queue.advance` job.
    pub(crate) async fn run_merge_queue(
        &self,
        job: &slath_db::jobs::LeasedJob,
    ) -> std::result::Result<(), slath_db::worker::JobError> {
        use slath_db::worker::JobError;
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo: Option<RepoId> = text("repo_id").and_then(|id| id.parse().ok());
        let (Some(repo), Some(branch)) = (repo, text("branch")) else {
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        let retry = |e: ServiceError| JobError::Retry(e.to_string());
        for _ in 0..MAX_STEPS {
            if !self.queue_step(repo, branch).await.map_err(retry)? {
                return Ok(());
            }
        }
        self.wake_queue(repo, branch).await;
        Ok(())
    }

    /// Lands, removes, or builds one entry. Returns whether anything
    /// changed, so that there may be more to do.
    async fn queue_step(&self, repo: RepoId, branch: &str) -> Result<bool> {
        let target = RefName::branch(branch.as_bytes()).map_err(ServiceError::internal)?;
        // A landing keeps this lock from before it moves the branch until its
        // entry is gone, so the branch and the entries fit together.
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, repo, branch).await?;
        let entries = db::entries(&mut *tx, repo, branch).await?;
        let open = db::candidates(&mut *tx, repo, branch).await?;
        if entries.is_empty() && open.is_empty() {
            return Ok(false);
        }
        let head = slath_git::refs::read(&self.runner, &self.repo_path(repo), &target)
            .await
            .map_err(ServiceError::internal)?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let minutes = self.merge_queue_of(repo, branch).await?;
        let mut base = head.as_ref().map(|h| h.as_str().to_owned());
        let mut kept: Vec<Uuid> = Vec::new();
        // Who has added what's in the last one of them.
        let mut people: Vec<Uuid> = Vec::new();
        let most = self.config.limits.merge_queue_candidates;
        for entry in &entries {
            let id = MergeRequestId::from_uuid(entry.mr_id);
            let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
                continue;
            };
            let (Some(minutes), Some(on)) = (minutes, &base) else {
                let why = Left::new("no_queue", format!("{branch} has no merge queue anymore."));
                self.leave_queue(&m, None, &why).await?;
                return Ok(true);
            };
            if let Some(why) = no_longer_valid(entry, &m) {
                self.leave_queue(&m, None, &why).await?;
                return Ok(true);
            }
            if kept.len() >= most {
                break;
            }
            let is_first = kept.is_empty();
            // If what refused it has landed, it can't wait for that anymore:
            // it's built once more, and leaves.
            if !is_first && entry.refused_on.as_ref() == Some(on) {
                continue;
            }
            people.push(entry.added_by);
            let mut built = open.iter();
            let found = built.find(|c| c.base_oid == *on && c.places == [entry.place]);
            let Some(candidate) = found else {
                match self.build_candidate(entry, &m, on, &people).await? {
                    Attempt::Built => return Ok(true),
                    Attempt::Refused(why, _) if is_first => {
                        self.leave_queue(&m, None, &why).await?;
                        return Ok(true);
                    }
                    // It may work without what's ahead, so those behind it
                    // don't wait for it.
                    Attempt::Refused(why, files) => {
                        people.pop();
                        let why = match files.as_slice() {
                            [] => why.detail,
                            files => format!(
                                "It conflicts with a change ahead in: {}.",
                                files.join(", ")
                            ),
                        };
                        db::set_refused(&self.pool, id, Some((&why, on))).await?;
                        continue;
                    }
                }
            };
            if is_first {
                match self.verdict(entry, &m, candidate, minutes).await? {
                    Verdict::Waits => {}
                    Verdict::Leaves(why) => {
                        self.leave_queue(&m, None, &why).await?;
                        return Ok(true);
                    }
                    Verdict::Lands => {
                        if let Some(why) = self.land_candidate(entry, &m, candidate).await? {
                            self.leave_queue(&m, None, &why).await?;
                        }
                        return Ok(true);
                    }
                }
            }
            kept.push(candidate.id);
            base = Some(candidate.commit_oid.clone());
        }
        let stale = open.into_iter().filter(|c| !kept.contains(&c.id));
        let stale: Vec<Candidate> = stale.collect();
        let ids: Vec<Uuid> = stale.iter().map(|c| c.id).collect();
        if !ids.is_empty() {
            let why = Some("What's ahead of it changed.");
            db::end_candidates(&self.pool, &ids, "dropped", why).await?;
            self.clean_up(repo, &stale).await;
        }
        Ok(false)
    }

    /// Who added an entry, and their access, if they may still merge.
    async fn queuer(&self, entry: &Entry) -> Result<Option<(Subject, RepoAccess)>> {
        let id = UserId::from_uuid(entry.added_by);
        let Some(user) = slath_db::users::get(&self.pool, id).await? else {
            return Ok(None);
        };
        let subject = crate::notifications::user_subject(id, &user);
        let repo = RepoId::from_uuid(entry.repo_id);
        match self
            .repo_access_by_id(&subject, repo, Action::RepoRead)
            .await
        {
            Ok(a) if a.can(&subject, Action::MrMerge) => Ok(Some((subject, a))),
            Ok(_)
            | Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Builds the commit that lands if everything ahead does, on the commit
    /// `on`, and has it tested. `people` have added what's in it.
    async fn build_candidate(
        &self,
        entry: &Entry,
        m: &MergeRequest,
        on: &str,
        people: &[Uuid],
    ) -> Result<Attempt> {
        let Some((subject, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return Ok(Attempt::Refused(
                Left::new("no_permission", why),
                Vec::new(),
            ));
        };
        let result = match self.build_entry(&subject, (&a, m), entry, &oid(on)?).await {
            Ok(result) => result,
            Err(e) => {
                let (reason, files) = match &e {
                    ServiceError::Conflict(c) if c.code == ConflictCode::MergeConflicts => {
                        ("conflicts", c.paths())
                    }
                    _ => ("requirements", Vec::new()),
                };
                return Ok(Attempt::Refused(Left::new(reason, refusal(e)?), files));
            }
        };
        let (commit, kept) = result;
        let new = NewCandidate {
            repo: m.repo_id,
            target_branch: &entry.target_branch,
            mr_ids: &[entry.mr_id],
            head_oids: std::slice::from_ref(&entry.head_oid),
            places: &[entry.place],
            base_oid: on,
            commit_oid: commit.as_str(),
            built: &serde_json::to_value(kept).map_err(ServiceError::internal)?,
        };
        // A fast-forward adds nothing that wasn't tested.
        let checks = self.candidate_checks(&a, m, entry, commit.as_str()).await?;
        let is_tested = checks.requirements.iter().all(|r| r.state == "met");
        let number = u32::try_from(m.number).map_err(ServiceError::internal)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, m.repo_id, &entry.target_branch).await?;
        let now = db::get(&mut *tx, m.id).await?;
        if now.is_none_or(|now| now.place != entry.place) {
            // It has landed or left meanwhile.
            return Ok(Attempt::Built);
        }
        let Some(id) = db::insert_candidate(&mut *tx, &new).await? else {
            // Another job was faster.
            return Ok(Attempt::Built);
        };
        db::set_refused(&mut *tx, m.id, None).await?;
        if !is_tested {
            slath_db::jobs::enqueue(&mut *tx, &ci_queue_runs::trigger(id, people)).await?;
        }
        // Before others can see the candidate, so that it always has its
        // commit. If the transaction fails, the next one moves the ref.
        let name = slath_git::refs::mr_queued(number);
        slath_git::refs::set(&self.runner, &self.repo_path(m.repo_id), &name, &commit)
            .await
            .map_err(ServiceError::internal)?;
        tx.commit().await.map_err(ServiceError::internal)?;
        if !is_tested {
            let queuer = UserId::from_uuid(entry.added_by);
            self.webhook_candidate(queuer, m, (commit.as_str(), on))
                .await;
        }
        Ok(Attempt::Built)
    }

    async fn build_entry(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        entry: &Entry,
        on: &ObjectId,
    ) -> Result<(ObjectId, Kept)> {
        let message = entry.commit_message.as_deref();
        if matches!(entry.strategy.as_str(), "merge-commit" | "squash") {
            self.scan_message(a, m, &entry.strategy, message).await?;
        }
        let committer = self.identity(subject).await?;
        let ids = self.change_ids(m).await?;
        let head = oid(&entry.head_oid)?;
        let mut signatures = Vec::new();
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        let (commit, rest) = match &prefix {
            Some(p) => {
                self.build_prefix(
                    (a, m),
                    p,
                    (&entry.strategy, on, &oid(&p.head)?, &head),
                    &committer,
                    &ids,
                    message,
                    &mut signatures,
                )
                .await?
            }
            None => {
                let commit = self.build(
                    a,
                    m,
                    (&entry.strategy, on, &head),
                    &committer,
                    &ids,
                    message,
                    &mut signatures,
                );
                (commit.await?, None)
            }
        };
        let rest = rest.map(|rest| rest.as_str().to_owned());
        Ok((commit, Kept { rest, signatures }))
    }

    /// What the required checks say about the commit that's tested for an
    /// entry.
    async fn candidate_checks(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        entry: &Entry,
        commit: &str,
    ) -> Result<crate::statuses::Checks> {
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        self.checks_of_landing(a, m, prefix.as_ref(), commit).await
    }

    /// What to do with the first entry, whose candidate builds on the
    /// target itself.
    async fn verdict(
        &self,
        entry: &Entry,
        m: &MergeRequest,
        candidate: &Candidate,
        minutes: i32,
    ) -> Result<Verdict> {
        let leaves = |reason, why: String| Ok(Verdict::Leaves(Left::new(reason, why)));
        let Some((_, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return leaves("no_permission", why.to_owned());
        };
        let reasons = |requirements: &[crate::mr_reviews::Requirement], state: &str| {
            let of = requirements.iter().filter(|r| r.state == state);
            of.map(|r| r.reason.clone()).collect::<Vec<_>>().join(" ")
        };
        let commit = &candidate.commit_oid;
        let checks = self.candidate_checks(&a, m, entry, commit).await?;
        if checks.has_failed {
            return leaves("checks", reasons(&checks.requirements, "unmet"));
        }
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        let mb = self.mr_mergeability_upto(&a, m, prefix.as_ref()).await?;
        let unmet = reasons(&mb.requirements, "unmet");
        if !unmet.is_empty() {
            return leaves("requirements", unmet);
        }
        if mb.mergeable && checks.requirements.iter().all(|r| r.state == "met") {
            return Ok(Verdict::Lands);
        }
        let waited = time::OffsetDateTime::now_utc() - candidate.created_at;
        if waited > time::Duration::minutes(minutes.into()) {
            let open = checks.requirements.iter().filter(|r| r.state != "met");
            let open = open
                .map(|r| r.reason.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let why = format!("There was no result after {minutes} minutes. {open}");
            return leaves("timeout", why);
        }
        Ok(Verdict::Waits)
    }

    /// Lands what was tested. Returns why it can't, if that isn't only
    /// because the target has moved.
    async fn land_candidate(
        &self,
        entry: &Entry,
        m: &MergeRequest,
        candidate: &Candidate,
    ) -> Result<Option<Left>> {
        let Some((subject, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return Ok(Some(Left::new("no_permission", why)));
        };
        let input = MergeInput {
            strategy: Some(entry.strategy.clone()),
            expected_head_oid: entry.head_oid.clone(),
            commit_message: entry.commit_message.clone(),
            delete_source: entry.delete_source,
            upto_change: entry.upto_change.clone(),
        };
        let built = Built::of(candidate)?;
        let merged = self
            .merge_one(&subject, (a, m.clone()), &input, Some(&built))
            .await;
        match merged {
            Ok(merged) => {
                // Its runs go on: what they find is about the branch now.
                self.remove_candidate_refs(m.repo_id, candidate).await;
                let setter = UserId::from_uuid(entry.added_by);
                let outcome = format!("It landed on {}.", entry.target_branch);
                self.notify_mr(None, &merged, MrActivity::AutoMerge { setter, outcome })
                    .await;
                Ok(None)
            }
            // The next step builds it again, or finds that it has landed.
            Err(ServiceError::Conflict(c))
                if matches!(c.code, ConflictCode::RefMoved | ConflictCode::NotOpen) =>
            {
                Ok(None)
            }
            Err(e) => Ok(Some(Left::new("requirements", refusal(e)?))),
        }
    }
}

/// Why an entry can't stay, whatever its checks say.
fn no_longer_valid(entry: &Entry, m: &MergeRequest) -> Option<Left> {
    if m.state != "open" {
        return Some(Left::closed());
    }
    if m.target_branch != entry.target_branch {
        return Some(Left::new("target", "It goes into another branch now."));
    }
    // The transaction of a push takes it out, so this is only a safeguard.
    if m.head_oid.as_deref() != Some(entry.head_oid.as_str()) {
        return Some(Left::new("push", "There's a new revision."));
    }
    None
}
