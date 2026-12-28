// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The merge queue: changes land one after the other, each tested as the
//! very commit that the branch then points to. Two that pass alone can't
//! break the branch together, and nobody has to update their branch.
//!
//! For the first entries of a queue Slath builds the commits that would
//! land, each on the one ahead, and has all of them tested at the same
//! time. When the first has passed, it lands, and the tests of the next go
//! on, since it was built on that commit. When it fails, it leaves, and
//! those behind it are built again. The failure of a later one doesn't
//! count until it's the first: it may come from what's ahead.
//!
//! A rule can have [several](crate::merge_queue_batches) tested as one
//! commit when many wait, and those of
//! [different projects](crate::merge_queue_lanes) independently.
//!
//! [The steps](crate::merge_queue_steps) are done by a job. Here is how
//! entries come and go, and what wakes it.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_db::merge_queue::{self as db, About, Candidate, Entry, NewEntry};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::refs::RefUpdateError;
use uuid::Uuid;

use crate::error::{Result, ServiceError};
use crate::merge::MergeInput;
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services, conflicts};

/// The job that takes the queue of a branch as far as it gets.
pub const MERGE_QUEUE: &str = "merge_queue.advance";

/// Why an entry leaves its queue without landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Left {
    /// `manual`, `push`, `closed`, `target`, `no_queue`, `no_permission`,
    /// `checks`, `requirements`, `conflicts`, or `timeout`.
    pub(crate) reason: &'static str,
    /// The cause, as a sentence.
    pub(crate) detail: String,
}

impl Left {
    pub(crate) fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self { reason, detail }
    }

    pub(crate) fn closed() -> Self {
        Self::new("closed", "It isn't open anymore.")
    }
}

/// The queue of a branch.
#[derive(Debug, Clone)]
pub struct Queue {
    pub branch: String,
    /// How long an entry may wait for its checks; `None` if changes don't
    /// land through a queue.
    pub minutes: Option<i32>,
    /// How many wait in all.
    pub length: usize,
    /// The first of them.
    pub entries: Vec<(Queued, About)>,
}

/// Where a merge request is in its queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queued {
    pub entry: Entry,
    /// From 1.
    pub position: usize,
    /// How many wait in all.
    pub length: usize,
    /// The commit that's tested for it, once there's one.
    pub candidate: Option<String>,
    /// The numbers of the merge requests that are tested as this commit, in
    /// their order; empty if it's the only one.
    pub batch: Vec<i32>,
    /// If changes to different projects don't wait for each other there,
    /// what this one has in common with others.
    pub lanes: Option<InLanes>,
}

/// The lanes that an entry is in, and what follows from them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct InLanes {
    /// It touches files outside every project, or nobody can tell what it
    /// touches: it's in all of them.
    pub all: bool,
    pub projects: Vec<String>,
    /// How many targets a build tool has reported for it.
    pub targets: usize,
    /// The numbers of the merge requests that it waits for, the first to
    /// land first.
    #[serde(skip)]
    pub behind: Vec<i32>,
}

impl InLanes {
    /// What the queue has left for an entry, with the numbers of those that
    /// are still in the queue.
    fn of(entry: &Entry, places: &[(i64, i32)]) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Behind {
            behind: Vec<i64>,
        }
        let plan = entry.plan.as_ref()?;
        let lanes: Self = serde::Deserialize::deserialize(plan).ok()?;
        let Behind { behind } = serde::Deserialize::deserialize(plan).ok()?;
        let still = places.iter().filter(|(place, _)| behind.contains(place));
        Some(Self {
            behind: still.map(|(_, number)| *number).collect(),
            ..lanes
        })
    }
}

impl Queued {
    fn all(entries: Vec<Entry>, candidates: &[Candidate], places: &[(i64, i32)]) -> Vec<Self> {
        let length = entries.len();
        let of = |entry: &Entry| {
            let mut own = candidates.iter().rev();
            own.find(|c| c.places.contains(&entry.place))
        };
        let batch = |c: &Candidate| {
            let its = places.iter().filter(|(place, _)| c.places.contains(place));
            let its = its.map(|(_, number)| *number).collect::<Vec<i32>>();
            (its.len() > 1).then_some(its)
        };
        let entries = entries.into_iter().enumerate();
        entries
            .map(|(at, entry)| Self {
                position: at + 1,
                length,
                candidate: of(&entry).map(|c| c.commit_oid.clone()),
                batch: of(&entry).and_then(batch).unwrap_or_default(),
                lanes: InLanes::of(&entry, places),
                entry,
            })
            .collect()
    }

    /// How many have to land or leave before it's its turn.
    #[must_use]
    pub fn ahead(&self) -> usize {
        let lanes = self.lanes.as_ref();
        lanes.map_or(self.position - 1, |lanes| lanes.behind.len())
    }

    /// `testing`, `blocked` (it can't be tested yet, see
    /// [`Entry::waits_for`]), or `waiting`.
    #[must_use]
    pub const fn state(&self) -> &'static str {
        match (&self.candidate, &self.entry.waits_for) {
            (Some(_), _) => "testing",
            (None, Some(_)) => "blocked",
            (None, None) => "waiting",
        }
    }
}

impl Services {
    /// How long an entry may wait for its checks, in minutes, if changes to
    /// this branch land through a queue.
    pub async fn merge_queue_of(&self, repo: RepoId, branch: &str) -> Result<Option<i32>> {
        let rules = slath_db::protections::list(&self.pool, repo).await?;
        Ok(crate::protections::effective(&rules, branch.as_bytes()).merge_queue)
    }

    /// Refuses to merge directly into a branch with a queue.
    pub(crate) async fn refuse_queued_target(&self, m: &MergeRequest) -> Result<()> {
        if self
            .merge_queue_of(m.repo_id, &m.target_branch)
            .await?
            .is_none()
        {
            return Ok(());
        }
        Err(ServiceError::coded(
            ConflictCode::MergeQueue,
            format!(
                "Changes land on {} through its merge queue: add it there.",
                m.target_branch
            ),
        ))
    }

    /// Adds a merge request to the queue of its target. It has to meet the
    /// requirements for merging, but doesn't have to be up to date. Adding
    /// it twice changes nothing.
    pub async fn queue_mr(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        input: &MergeInput,
    ) -> Result<MergeRequest> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        self.add_to_queue(subject, (&a, &m), input).await?;
        slath_db::merge_requests::get_by_id(&self.pool, m.id)
            .await?
            .ok_or(ServiceError::NotFound)
    }

    pub(crate) async fn add_to_queue(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        input: &MergeInput,
    ) -> Result<()> {
        if self.mr_linked(m.id).await? {
            return Err(ServiceError::conflict(crate::mr_groups::LINKED.into()));
        }
        let checked = self.check_merge(subject, (a, m), input).await?;
        if self
            .merge_queue_of(m.repo_id, &m.target_branch)
            .await?
            .is_none()
        {
            return Err(ServiceError::conflict(format!(
                "{} has no merge queue: merge it directly.",
                m.target_branch
            )));
        }
        let lands = checked.prefix.as_ref().map(|p| p.head.as_str());
        let lands = lands.unwrap_or(&input.expected_head_oid);
        let folders = self.folders_of_landing(m, lands).await;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock(&mut *tx, m.id).await?;
        // A commit pushed meanwhile waits for the lock, or is seen here.
        match slath_db::merge_requests::get_by_id(&mut *tx, m.id).await? {
            Some(now) if now.state == "open" && now.head_oid == m.head_oid => {}
            now => return Err(conflicts::changed_while_merging(now.as_ref(), m)),
        }
        let entry = NewEntry {
            folders: folders.as_deref(),
            mr: m.id,
            repo: m.repo_id,
            target_branch: &m.target_branch,
            added_by: checked.user,
            head_oid: &input.expected_head_oid,
            strategy: &checked.strategy,
            commit_message: input.commit_message.as_deref(),
            delete_source: input.delete_source,
            // The whole stack is no part of it.
            upto_change: input
                .upto_change
                .as_deref()
                .filter(|_| checked.prefix.is_some()),
        };
        if !db::add(&mut *tx, &entry).await? {
            return Ok(());
        }
        slath_db::merge_requests::take_auto_merge(&mut *tx, m.id).await?;
        slath_db::issues::insert_event(
            &mut *tx,
            m.repo_id,
            "merge_request",
            *m.id.as_uuid(),
            Some(checked.user),
            "queued",
            &serde_json::json!({"target": m.target_branch, "strategy": checked.strategy}),
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit(
            subject,
            "mr.queue",
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*m.repo_id.as_uuid()),
            serde_json::json!({"number": m.number, "strategy": checked.strategy,
                "head_oid": input.expected_head_oid, "upto_change": entry.upto_change}),
        )
        .await;
        self.wake_queue(m.repo_id, &m.target_branch).await;
        Ok(())
    }

    /// Whether the subject may take an entry out of its queue: whoever
    /// added it, and anyone who may merge.
    #[must_use]
    pub fn may_leave_queue(&self, subject: &Subject, a: &RepoAccess, entry: &Entry) -> bool {
        let is_own = matches!(subject, Subject::User { id, .. } if *id.as_uuid() == entry.added_by);
        is_own || a.can(subject, Action::MrMerge)
    }

    /// Takes a merge request out of its queue by hand. One that isn't in a
    /// queue stays as it is.
    pub async fn unqueue_mr(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let Some(entry) = db::get(&self.pool, m.id).await? else {
            return Ok(());
        };
        if !self.may_leave_queue(subject, &a, &entry) {
            return Err(a.refusal());
        }
        let by = match subject {
            Subject::User { id, .. } => Some(*id),
            _ => None,
        };
        let why = Left::new("manual", "Someone took it out.");
        self.leave_queue(&m, by, &why).await?;
        self.audit(
            subject,
            "mr.dequeue",
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*m.repo_id.as_uuid()),
            serde_json::json!({"number": m.number}),
        )
        .await;
        Ok(())
    }

    /// Where a merge request is in its queue; `None` if it isn't in one.
    pub async fn mr_queued(&self, m: &MergeRequest) -> Result<Option<Queued>> {
        if m.state != "open" {
            return Ok(None);
        }
        let Some(entry) = db::get(&self.pool, m.id).await? else {
            return Ok(None);
        };
        let mut all = self
            .queued(m.repo_id, &entry.target_branch)
            .await?
            .into_iter();
        Ok(all.find(|q| q.entry.mr_id == entry.mr_id))
    }

    /// Where those of these merge requests are that wait in a queue.
    pub(crate) async fn queued_of(&self, mrs: &[Uuid]) -> Result<HashMap<Uuid, Queued>> {
        let mut queued = HashMap::new();
        for (repo, branch) in db::queues_of(&self.pool, mrs).await? {
            let entries = self.queued(repo, &branch).await?.into_iter();
            queued.extend(entries.map(|q| (q.entry.mr_id, q)));
        }
        Ok(queued)
    }

    async fn queued(&self, repo: RepoId, branch: &str) -> Result<Vec<Queued>> {
        let entries = db::entries(&self.pool, repo, branch).await?;
        let candidates = db::candidates(&self.pool, repo, branch).await?;
        let has_plan = entries.iter().any(|e| e.plan.is_some());
        let places = if has_plan || candidates.iter().any(|c| c.places.len() > 1) {
            db::places(&self.pool, repo, branch).await?
        } else {
            Vec::new()
        };
        Ok(Queued::all(entries, &candidates, &places))
    }

    /// Who waits to land on a branch (by default the default branch), first
    /// to last, for whoever can see the merge requests.
    pub async fn merge_queue(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        branch: Option<&str>,
    ) -> Result<Queue> {
        let a = self.mrs_access(subject, ns, repo, Action::RepoRead).await?;
        let branch = branch.map(str::trim).filter(|b| !b.is_empty());
        let branch = branch.unwrap_or(&a.repo.default_branch).to_owned();
        let mut queued = self.queued(a.repo.id, &branch).await?;
        let length = queued.len();
        queued.truncate(self.config.limits.api_page_max);
        let ids: Vec<Uuid> = queued.iter().map(|q| q.entry.mr_id).collect();
        let about = db::about(&self.pool, &ids).await?.into_iter();
        let mut about: HashMap<Uuid, About> = about.map(|about| (about.mr_id, about)).collect();
        // One that has landed meanwhile isn't of interest anymore.
        let entries = queued.into_iter();
        let entries = entries.filter_map(|q| about.remove(&q.entry.mr_id).map(|m| (q, m)));
        Ok(Queue {
            minutes: self.merge_queue_of(a.repo.id, &branch).await?,
            branch,
            length,
            entries: entries.collect(),
        })
    }

    /// The branches that changes land on through a queue, with how many wait:
    /// the default branch first, then those where somebody waits.
    pub async fn merge_queues(&self, a: &RepoAccess) -> Result<Vec<(String, i64)>> {
        let default = &a.repo.default_branch;
        let queues = db::queues(&self.pool, Some(a.repo.id)).await?.into_iter();
        let mut queues: Vec<_> = queues.map(|(_, branch, n)| (branch, n)).collect();
        if let Some(at) = queues.iter().position(|(branch, _)| branch == default) {
            queues[..=at].rotate_right(1);
        } else if self.merge_queue_of(a.repo.id, default).await?.is_some() {
            queues.insert(0, (default.clone(), 0));
        }
        Ok(queues)
    }

    /// Takes a merge request out of its queue and says why, on its page and
    /// to whoever added it, unless they did it.
    pub(crate) async fn leave_queue(
        &self,
        m: &MergeRequest,
        actor: Option<UserId>,
        why: &Left,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(entry) = db::take(&mut *tx, m.id).await? else {
            return Ok(());
        };
        note_left(&mut tx, m, actor, why).await?;
        let own = db::candidates(&mut *tx, m.repo_id, &entry.target_branch).await?;
        let own = own.into_iter().filter(|c| c.mr_ids.contains(&entry.mr_id));
        let own: Vec<Candidate> = own.collect();
        let outcome = match why.reason {
            "checks" | "timeout" => "failed",
            _ => "dropped",
        };
        let ids: Vec<Uuid> = own.iter().map(|c| c.id).collect();
        db::end_candidates(&mut *tx, &ids, outcome, Some(&why.detail)).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.clean_up(m.repo_id, &own).await;
        self.tell_queuer(m, &entry, actor, why).await;
        self.wake_queue(m.repo_id, &entry.target_branch).await;
        Ok(())
    }

    /// What a new revision with the commit `head` means for an entry, in
    /// the transaction that records it: nobody has seen this commit, so it
    /// leaves. If it was pushed by whoever had added the entry, it comes
    /// back once it's ready. Returns whom to tell.
    pub(crate) async fn queue_after_push(
        tx: &mut sqlx::PgConnection,
        m: &MergeRequest,
        pusher: Option<UserId>,
        head: &str,
    ) -> Result<Option<(Entry, Left)>> {
        let Some(entry) = db::take(&mut *tx, m.id).await? else {
            return Ok(None);
        };
        let owner = UserId::from_uuid(entry.added_by);
        let why = if pusher == Some(owner) && entry.upto_change.is_none() {
            slath_db::merge_requests::set_auto_merge(&mut *tx, m.id, owner, &entry.strategy, head)
                .await?;
            Left::new("push", "A new revision takes its place once it's ready.")
        } else if pusher == Some(owner) {
            Left::new("push", "There's a new revision.")
        } else {
            Left::new("push", "Someone else pushed a new revision.")
        };
        note_left(tx, m, pusher, &why).await?;
        Ok(Some((entry, why)))
    }

    /// Tells whoever had added an entry why it has left.
    pub(crate) async fn tell_queuer(
        &self,
        m: &MergeRequest,
        entry: &Entry,
        actor: Option<UserId>,
        why: &Left,
    ) {
        let setter = UserId::from_uuid(entry.added_by);
        if actor == Some(setter) {
            return;
        }
        let outcome = format!(
            "It left the merge queue for {}: {}",
            entry.target_branch, why.detail
        );
        self.notify_mr(None, m, MrActivity::AutoMerge { setter, outcome })
            .await;
    }

    /// Removes what a candidate has left behind once it isn't tested
    /// anymore: its ref, and the CI runs that go on. What fails here only
    /// costs time or room.
    pub(crate) async fn clean_up(&self, repo: RepoId, ended: &[Candidate]) {
        for candidate in ended {
            self.remove_candidate_refs(repo, candidate).await;
            if let Err(e) = self
                .cancel_candidate_runs(repo, &candidate.commit_oid)
                .await
            {
                tracing::warn!(error = %e, "cancelling the runs of a merge queue's commit failed");
            }
        }
    }

    pub(crate) async fn remove_candidate_refs(&self, repo: RepoId, candidate: &Candidate) {
        if let Err(e) = self.try_removing_refs(repo, candidate).await {
            tracing::warn!(error = %e, "removing the ref of a merge queue's commit failed");
        }
    }

    async fn try_removing_refs(&self, repo: RepoId, candidate: &Candidate) -> Result<()> {
        let commit = ObjectId::parse(&candidate.commit_oid).map_err(ServiceError::internal)?;
        for id in &candidate.mr_ids {
            let id = MergeRequestId::from_uuid(*id);
            let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
                continue;
            };
            let number = u32::try_from(m.number).map_err(ServiceError::internal)?;
            let name = slath_git::refs::mr_queued(number);
            let dir = self.repo_path(repo);
            // It may point to a newer one already.
            let removed =
                slath_git::refs::update_cas(&self.runner, &dir, &name, None, Some(&commit)).await;
            match removed {
                Ok(()) | Err(RefUpdateError::Conflict { .. }) => {}
                Err(e) => return Err(ServiceError::internal(e)),
            }
        }
        Ok(())
    }

    /// Has the queue of a branch go on. A failure is only logged: a sweep
    /// comes by every minute.
    pub(crate) async fn wake_queue(&self, repo: RepoId, branch: &str) {
        let payload = serde_json::json!({"repo_id": repo.to_string(), "branch": branch});
        let job = slath_db::jobs::NewJob::new("default", MERGE_QUEUE, payload);
        if let Err(e) = slath_db::jobs::enqueue(&self.pool, &job).await {
            tracing::warn!(error = %e, repo = %repo, "waking a merge queue failed");
        }
    }

    /// Has the queues go on for which `commit` is tested.
    pub(crate) async fn wake_queues_of(&self, repo: RepoId, commit: &str) {
        match db::tested_for(&self.pool, repo, commit).await {
            Ok(branches) => {
                for branch in branches {
                    self.wake_queue(repo, &branch).await;
                }
            }
            Err(e) => tracing::warn!(error = %e, "finding the merge queues of a commit failed"),
        }
    }

    /// Has the queue of a merge request go on, if it's in one: its
    /// requirements may have changed.
    pub(crate) async fn wake_queue_of(&self, mr: MergeRequestId) {
        match db::get(&self.pool, mr).await {
            Ok(Some(entry)) => {
                self.wake_queue(RepoId::from_uuid(entry.repo_id), &entry.target_branch)
                    .await;
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "finding a merge queue's entry failed"),
        }
    }

    /// Has the queues of a repository go on, after its rules have changed.
    pub(crate) async fn wake_queues_in(&self, repo: RepoId) {
        match db::queues(&self.pool, Some(repo)).await {
            Ok(queues) => {
                for (_, branch, _) in queues {
                    self.wake_queue(repo, &branch).await;
                }
            }
            Err(e) => tracing::warn!(error = %e, "finding a repository's merge queues failed"),
        }
    }

    /// Has all queues go on, for those whose time is up and for events that
    /// got lost.
    pub async fn sweep_merge_queues(&self) -> Result<()> {
        for (repo, branch, _) in db::queues(&self.pool, None).await? {
            self.wake_queue(repo, &branch).await;
        }
        Ok(())
    }
}

async fn note_left(
    tx: &mut sqlx::PgConnection,
    m: &MergeRequest,
    actor: Option<UserId>,
    why: &Left,
) -> Result<()> {
    slath_db::issues::insert_event(
        tx,
        m.repo_id,
        "merge_request",
        *m.id.as_uuid(),
        actor,
        "dequeued",
        &serde_json::json!({"target": m.target_branch, "reason": why.reason, "detail": why.detail}),
    )
    .await?;
    Ok(())
}
