// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the [merge queue](crate::merge_queue) does with its entries: it
//! builds the commits that would land, has them tested, and lands them.
//!
//! One job takes the queue of a branch as far as it gets, whatever has
//! happened. It can run twice, also at the same time: each step holds for
//! only one of them.

use std::collections::BTreeSet;

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_core::lanes::{Lanes, Line};
use slath_db::merge_queue::{self as db, Candidate, Entry, Landing, NewCandidate};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use uuid::Uuid;

use crate::error::{Result, ServiceError};
use crate::merge::MergeInput;
use crate::merge_queue::Left;
use crate::merge_queue_lanes::{Known, Rule, Tested, still_fits};
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services, ci_queue_runs, conflicts};

/// More than a full queue needs. The rest is for the next job.
const MAX_STEPS: usize = 100;
/// How far back the landings on a branch are looked at. A candidate that's
/// older than so many is built again.
const LANDINGS: i64 = 200;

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
    /// With lanes, the commit that was tested, if this is another one.
    tested: Option<Tested>,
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
        Self::new(c.id, oid(&c.base_oid)?, (oid(&c.commit_oid)?, kept))
    }

    fn new(candidate: Uuid, base: ObjectId, (result, kept): (ObjectId, Kept)) -> Result<Self> {
        Ok(Self {
            candidate,
            base,
            result,
            rest: kept.rest.as_deref().map(oid).transpose()?,
            signatures: kept.signatures,
            tested: None,
        })
    }

    pub(crate) fn with_tested(self, tested: Tested) -> Self {
        let tested = Some(tested);
        Self { tested, ..self }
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

    /// Notes in the transaction of the merge that it came from the queue,
    /// and what was tested.
    pub(crate) async fn landed(
        &self,
        tx: &mut sqlx::PgConnection,
        (m, user): (&MergeRequest, UserId),
        detail: &mut serde_json::Value,
    ) -> Result<()> {
        db::take(&mut *tx, m.id).await?;
        let (base, result) = (self.base.as_str(), self.result.as_str());
        db::land(&mut *tx, self.candidate, (base, result)).await?;
        detail["queue"] = true.into();
        let exact = Tested::exactly(result);
        let tested = self.tested.as_ref().unwrap_or(&exact);
        let mut entry = tested.detail();
        if self.tested.is_some() {
            detail["tested"] = entry.clone();
        }
        entry["landed_oid"] = result.into();
        let entry = slath_db::mr_ledger::NewEntry {
            revision_seq: Some(m.revisions),
            kind: "queue_tested",
            detail: entry,
            actor: Some(user),
            ..Default::default()
        };
        slath_db::mr_ledger::append(&mut *tx, m.id, &entry).await?;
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

/// A queue as one step sees it.
struct Queue {
    repo: RepoId,
    /// The commit that the branch points to.
    head: ObjectId,
    rule: Rule,
    entries: Vec<Entry>,
    /// The candidates that are tested.
    open: Vec<Candidate>,
    /// What has landed last, the newest first.
    landings: Vec<Landing>,
}

/// How far an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stand {
    /// Its candidate, as the place in [`Queue::open`].
    Tested(usize),
    /// Its turn to be tested hasn't come.
    Waits,
    /// It doesn't work with what's ahead of it.
    Refused,
}

/// What a candidate is built on.
struct Base {
    /// The commit, if there's one already with all that's ahead.
    commit: Option<String>,
    /// The candidates in it that haven't landed yet.
    ahead: Vec<Uuid>,
    /// Tells it from others.
    key: String,
}

impl Queue {
    /// How many commits are tested at once.
    fn most(&self, limits: &slath_core::config::Limits) -> usize {
        if self.rule.lanes {
            limits.merge_queue_lane_candidates
        } else {
            limits.merge_queue_candidates
        }
    }

    /// What an entry is built on that waits for those at the places `ahead`.
    fn base(&self, ahead: &BTreeSet<usize>, stands: &[Stand]) -> Base {
        let candidates = ahead.iter().filter_map(|&i| match stands[i] {
            Stand::Tested(at) => Some(&self.open[at]),
            Stand::Waits | Stand::Refused => None,
        });
        let candidates: Vec<&Candidate> = candidates.collect();
        let head = self.head.as_str();
        let ids: Vec<Uuid> = candidates.iter().map(|c| c.id).collect();
        let commit = match candidates.split_last() {
            None => Some(head),
            // Without lanes everything is in one line. With them the last
            // one may not hold all of it, or miss what has landed since.
            Some((last, others)) => {
                let holds_all = others.iter().all(|c| last.ahead.contains(&c.id));
                let is_current = last.target_oid.as_deref() == Some(head) && holds_all;
                (is_current || !self.rule.lanes).then_some(last.commit_oid.as_str())
            }
        };
        let key = commit.map_or_else(
            || {
                let ids: Vec<String> = ids.iter().map(Uuid::to_string).collect();
                format!("{head}+{}", ids.join("+"))
            },
            str::to_owned,
        );
        Base {
            commit: commit.map(str::to_owned),
            ahead: ids,
            key,
        }
    }

    /// The place of the candidate that's tested for an entry, if it's still
    /// good.
    fn candidate_of(&self, entry: &Entry, base: &Base) -> Option<usize> {
        let (head, landings) = (self.head.as_str(), self.landings.as_slice());
        self.open.iter().position(|c| {
            c.places == [entry.place]
                && (base.commit.as_ref() == Some(&c.base_oid)
                    || self.rule.lanes && still_fits(c, &base.ahead, landings, head))
        })
    }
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
        let mut known = Known::default();
        for _ in 0..MAX_STEPS {
            let step = self.queue_step(repo, branch, &mut known).await;
            if !step.map_err(retry)? {
                return Ok(());
            }
        }
        self.wake_queue(repo, branch).await;
        Ok(())
    }

    /// Lands, removes, or builds one entry. Returns whether anything
    /// changed, so that there may be more to do.
    async fn queue_step(&self, repo: RepoId, branch: &str, known: &mut Known) -> Result<bool> {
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
        let landings = db::landings(&mut *tx, repo, branch, LANDINGS).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let rule = self.queue_rule(repo, branch).await?;
        let (Some(rule), Some(head)) = (rule, head) else {
            let Some(entry) = entries.first() else {
                self.drop_candidates(repo, open).await?;
                return Ok(false);
            };
            let why = Left::new("no_queue", format!("{branch} has no merge queue anymore."));
            return self.drop_entry(entry, &why).await;
        };
        if rule.lanes {
            self.refresh_lanes(repo, known).await?;
        }
        let queue = Queue {
            repo,
            head,
            rule,
            entries,
            open,
            landings,
        };
        let (mut line, mut stands) = (Line::default(), Vec::new());
        let mut kept: Vec<Uuid> = Vec::new();
        for (at, entry) in queue.entries.iter().enumerate() {
            let is_full = kept.len() >= queue.most(&self.config.limits);
            if is_full && !queue.rule.lanes {
                break;
            }
            let lanes = self.lanes_of(entry, &queue.rule, known).await?;
            let ahead = line.ahead_of(&lanes);
            let behind: Vec<i64> = ahead.iter().map(|&i| queue.entries[i].place).collect();
            self.note_plan(entry, &queue.rule, (&lanes, &behind))
                .await?;
            let is_late = ahead.len() >= self.config.limits.merge_queue_candidates;
            let stand = if is_full || is_late || ahead.iter().any(|&i| stands[i] == Stand::Waits) {
                Stand::Waits
            } else {
                match self
                    .stand(&queue, (at, &lanes, &ahead), &stands, known)
                    .await?
                {
                    Some(stand) => stand,
                    None => return Ok(true),
                }
            };
            match &stand {
                Stand::Tested(candidate) => {
                    kept.push(queue.open[*candidate].id);
                    line.push(at, lanes, ahead);
                }
                Stand::Waits => line.push(at, lanes, ahead),
                // It may work without what's ahead, so those behind it don't
                // wait for it.
                Stand::Refused => {}
            }
            stands.push(stand);
        }
        let stale = queue.open.into_iter().filter(|c| !kept.contains(&c.id));
        self.drop_candidates(repo, stale.collect()).await?;
        Ok(false)
    }

    /// How an entry stands that waits only for others that are tested, whose
    /// places in the queue are `ahead`. `None` if it has changed, so that
    /// the queue has to be read again.
    async fn stand(
        &self,
        queue: &Queue,
        (at, lanes, ahead): (usize, &Lanes, &BTreeSet<usize>),
        stands: &[Stand],
        known: &Known,
    ) -> Result<Option<Stand>> {
        let entry = &queue.entries[at];
        let id = MergeRequestId::from_uuid(entry.mr_id);
        let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
            return Ok(Some(Stand::Refused));
        };
        if let Some(why) = no_longer_valid(entry, &m) {
            self.leave_queue(&m, None, &why).await?;
            return Ok(None);
        }
        let base = queue.base(ahead, stands);
        // If what refused it has landed, it can't wait for that anymore:
        // it's built once more, and leaves.
        if !ahead.is_empty() && entry.refused_on.as_ref() == Some(&base.key) {
            return Ok(Some(Stand::Refused));
        }
        let Some(found) = queue.candidate_of(entry, &base) else {
            return match self
                .build_candidate(queue, (entry, &m), ahead, &base)
                .await?
            {
                Attempt::Built => Ok(None),
                Attempt::Refused(why, _) if ahead.is_empty() => {
                    self.leave_queue(&m, None, &why).await?;
                    Ok(None)
                }
                Attempt::Refused(why, files) => {
                    let why = match files.as_slice() {
                        [] => why.detail,
                        files => {
                            format!("It conflicts with a change ahead in: {}.", files.join(", "))
                        }
                    };
                    db::set_refused(&self.pool, id, Some((&why, &base.key))).await?;
                    Ok(Some(Stand::Refused))
                }
            };
        };
        if !ahead.is_empty() {
            return Ok(Some(Stand::Tested(found)));
        }
        let candidate = &queue.open[found];
        match self
            .verdict(entry, &m, candidate, queue.rule.minutes)
            .await?
        {
            Verdict::Waits => return Ok(Some(Stand::Tested(found))),
            Verdict::Leaves(why) => self.leave_queue(&m, None, &why).await?,
            Verdict::Lands => {
                let landed = self
                    .land_candidate(queue, (entry, &m), candidate, (lanes, known))
                    .await?;
                if let Some(why) = landed {
                    self.leave_queue(&m, None, &why).await?;
                }
            }
        }
        Ok(None)
    }

    async fn drop_entry(&self, entry: &Entry, why: &Left) -> Result<bool> {
        let id = MergeRequestId::from_uuid(entry.mr_id);
        if let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? {
            self.leave_queue(&m, None, why).await?;
        }
        Ok(true)
    }

    /// Stops testing what isn't going to land.
    async fn drop_candidates(&self, repo: RepoId, stale: Vec<Candidate>) -> Result<()> {
        let ids: Vec<Uuid> = stale.iter().map(|c| c.id).collect();
        if !ids.is_empty() {
            let why = Some("What's ahead of it changed.");
            db::end_candidates(&self.pool, &ids, "dropped", why).await?;
            self.clean_up(repo, &stale).await;
        }
        Ok(())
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

    /// Builds the commit that lands if everything `ahead` does, and has it
    /// tested.
    async fn build_candidate(
        &self,
        queue: &Queue,
        (entry, m): (&Entry, &MergeRequest),
        ahead: &BTreeSet<usize>,
        base: &Base,
    ) -> Result<Attempt> {
        let Some((subject, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return Ok(Attempt::Refused(
                Left::new("no_permission", why),
                Vec::new(),
            ));
        };
        let refused = |e: ServiceError| {
            let (reason, files) = match &e {
                ServiceError::Conflict(c) if c.code == ConflictCode::MergeConflicts => {
                    ("conflicts", c.paths())
                }
                _ => ("requirements", Vec::new()),
            };
            Ok(Attempt::Refused(Left::new(reason, refusal(e)?), files))
        };
        let on = match &base.commit {
            Some(commit) => oid(commit)?,
            None => match self.build_all(queue, ahead).await {
                Ok(on) => on,
                Err(e) => return refused(e),
            },
        };
        let result = match self.build_entry(&subject, (&a, m), entry, &on).await {
            Ok(result) => result,
            Err(e) => return refused(e),
        };
        let (commit, kept) = result;
        let (on, target) = (on.as_str(), queue.head.as_str());
        let new = NewCandidate {
            repo: m.repo_id,
            target_branch: &entry.target_branch,
            mr_ids: &[entry.mr_id],
            head_oids: std::slice::from_ref(&entry.head_oid),
            places: &[entry.place],
            base_oid: on,
            commit_oid: commit.as_str(),
            target_oid: target,
            ahead: &base.ahead,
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
        let open = db::candidates(&mut *tx, m.repo_id, &entry.target_branch).await?;
        let is_there = open.iter().any(|c| {
            c.places == new.places
                && c.ahead == new.ahead
                && c.target_oid.as_deref() == Some(target)
        });
        let id = if is_there {
            None
        } else {
            db::insert_candidate(&mut *tx, &new).await?
        };
        let Some(id) = id else {
            // Another job was faster.
            return Ok(Attempt::Built);
        };
        db::set_refused(&mut *tx, m.id, None).await?;
        if !is_tested {
            // Who has added what's in it, this one last.
            let people = ahead.iter().map(|&i| queue.entries[i].added_by);
            let people: Vec<Uuid> = people.chain([entry.added_by]).collect();
            slath_db::jobs::enqueue(&mut *tx, &ci_queue_runs::trigger(id, &people)).await?;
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

    /// The target with the changes of all these entries, for one that waits
    /// for independent lines, or for one from before the last landing.
    /// Nobody tests this commit: it only holds what the tested one is built
    /// on.
    async fn build_all(&self, queue: &Queue, ahead: &BTreeSet<usize>) -> Result<ObjectId> {
        let mut on = queue.head.clone();
        for &i in ahead {
            let entry = &queue.entries[i];
            let id = MergeRequestId::from_uuid(entry.mr_id);
            let m = slath_db::merge_requests::get_by_id(&self.pool, id).await?;
            let m = m.ok_or(ServiceError::NotFound)?;
            let (subject, a) = self.queuer(entry).await?.ok_or(ServiceError::Forbidden)?;
            (on, _) = self.build_entry(&subject, (&a, &m), entry, &on).await?;
        }
        Ok(on)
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

    /// What lands for a candidate that was built on another commit than the
    /// branch points to now, since other lanes have moved it. `None` if it
    /// has to be tested again.
    async fn rebuild(
        &self,
        queue: &Queue,
        (subject, a): (&Subject, &RepoAccess),
        (entry, m): (&Entry, &MergeRequest),
        candidate: &Candidate,
        (lanes, known): (&Lanes, &Known),
    ) -> Result<Option<Built>> {
        let built = match self.build_entry(subject, (a, m), entry, &queue.head).await {
            Ok(built) => built,
            Err(e) => {
                refusal(e)?;
                return Ok(None);
            }
        };
        let commits = (candidate, &built.0);
        let is_same = self.differs_only_elsewhere(queue.repo, commits, lanes, known);
        if !is_same.await? {
            return Ok(None);
        }
        let built = Built::new(candidate.id, queue.head.clone(), built)?;
        let line = (queue.landings.as_slice(), queue.head.as_str());
        Ok(Some(self.tested_as(built, candidate, line).await?))
    }

    /// Lands what was tested. Returns why it can't, if that isn't only
    /// because the target has moved.
    async fn land_candidate(
        &self,
        queue: &Queue,
        (entry, m): (&Entry, &MergeRequest),
        candidate: &Candidate,
        lanes: (&Lanes, &Known),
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
        let built = if candidate.base_oid == queue.head.as_str() {
            Built::of(candidate)?
        } else {
            let who = (&subject, &a);
            let rebuilt = self
                .rebuild(queue, who, (entry, m), candidate, lanes)
                .await?;
            let Some(built) = rebuilt else {
                self.drop_candidates(queue.repo, vec![candidate.clone()])
                    .await?;
                return Ok(None);
            };
            built
        };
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
