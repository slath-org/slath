// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workflows that test what the merge queue is about to land. They run
//! on the very commit that the branch then points to, and with its own
//! workflow files.
//!
//! Whoever adds a change to the queue vouches for its code, as they do by
//! merging it: right after landing it would run as theirs anyway. A commit
//! holds the changes ahead of it, too, so all who added those have to.

use slath_ci::github;
use slath_ci::start::starts;
use slath_core::authz::RepoState;
use slath_core::ids::{MergeRequestId, RepoId, RunId, UserId};
use slath_db::ci_runs as db;
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::merge_queue::Candidate;
use slath_db::worker::JobError;
use slath_git::args::RefName;
use slath_git::refs::read;
use slath_git::{ObjectId, browse};
use slath_workflow::event::Event;
use slath_workflow::expr::Object;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::ci_runs::{Trigger, WORKFLOW_TRIGGER, asks_for_paths, continue_later, end};
use crate::error::{Result, ServiceError};

/// The job that starts the workflows for a candidate, which goes into the
/// transaction that creates it.
pub(crate) fn trigger(candidate: Uuid, people: &[Uuid]) -> NewJob {
    let payload = serde_json::json!({
        "candidate": candidate,
        "people": people,
        "at": OffsetDateTime::now_utc().unix_timestamp_nanos().to_string(),
    });
    NewJob::new("default", WORKFLOW_TRIGGER, payload)
        .dedupe_key(format!("{WORKFLOW_TRIGGER}:queue:{candidate}"))
}

/// What a job knows about a candidate.
#[derive(serde::Deserialize)]
struct Asked {
    candidate: Uuid,
    /// Who added the changes in it, the newest one last.
    people: Vec<Uuid>,
    at: String,
}

impl Services {
    /// The `workflow.trigger` job of a candidate.
    pub(crate) async fn run_queue_trigger(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let invalid = || JobError::Permanent("the payload isn’t valid".to_owned());
        let asked: Asked = serde_json::from_value(job.payload.clone()).map_err(|_| invalid())?;
        let at = asked.at.parse().map_err(|_| invalid())?;
        let at = OffsetDateTime::from_unix_timestamp_nanos(at).map_err(|_| invalid())?;
        let found = slath_db::merge_queue::candidate(&self.pool, asked.candidate).await;
        let started = match found {
            Ok(Some((repo, branch, candidate))) => {
                let people = asked.people.into_iter().map(UserId::from_uuid).collect();
                self.start_for_candidate((repo, &branch), &candidate, people, at)
                    .await
            }
            // What's ahead of it has changed meanwhile.
            Ok(None) => Ok(()),
            Err(e) => Err(e.into()),
        };
        started.map_err(|e| JobError::Retry(e.to_string()))
    }

    async fn start_for_candidate(
        &self,
        (repo, branch): (RepoId, &str),
        candidate: &Candidate,
        people: Vec<UserId>,
        at: OffsetDateTime,
    ) -> Result<()> {
        let Some(newest) = candidate.mr_ids.last() else {
            return Ok(());
        };
        let newest = MergeRequestId::from_uuid(*newest);
        let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, newest).await? else {
            return Ok(());
        };
        let Some(repo) = slath_db::repos::get(&self.pool, repo).await? else {
            return Ok(());
        };
        if repo.state != RepoState::Active {
            return Ok(());
        }
        let dir = self.repo_path(repo.id);
        let commit = candidate.commit_oid.as_bytes();
        let commit = browse::resolve_commit(&self.runner, &dir, commit).await;
        let Some(commit) = commit.map_err(ServiceError::internal)? else {
            return Ok(());
        };
        let files = self.workflow_files(&repo, &commit).await?;
        if files.is_empty() {
            return Ok(());
        }
        let changed = if asks_for_paths(&files) {
            self.files_of_candidate(repo.id, branch, &commit).await
        } else {
            None
        };
        let affected = self.affected(&repo, &files, changed.as_deref()).await?;
        let (options, target) = (self.workflow_options(), branch.to_owned());
        let find = move || starts(files, &options, &Event::MergeGroup { target: &target });
        let started = self.render_document(find).await?;
        if started.is_empty() {
            return Ok(());
        }
        let actor = people.last().copied();
        let actor_name = self.ci_actor(actor).await?;
        let (server, id) = (self.web_base(), repo.id.to_string());
        let github = github::MergeGroup {
            place: github::Place {
                server: &server,
                owner: &repo.namespace,
                repository: &repo.name,
                id: &id,
                default_branch: &repo.default_branch,
                actor: &actor_name,
            },
            commit: commit.as_str(),
            number: m.number,
            target: branch,
            base: &candidate.base_oid,
            head: None,
        }
        .context();
        let queued_ref = github::queued_ref(m.number);
        let trigger = Trigger {
            repo: &repo,
            key: format!("queue:{}", candidate.id),
            event: "merge_group",
            commit: &commit,
            ref_name: queued_ref.as_bytes(),
            at,
            actor,
            mr: Some((*m.id.as_uuid(), m.revisions)),
            standing: self.standing(&repo, people).await?,
            is_by_known_author: false,
            github,
            inputs: Object::default(),
            changed_tests: None,
            affected,
        };
        self.start_all(&trigger, started).await
    }

    /// The files that differ from the target branch as it is, so the changes
    /// ahead of the candidate count, too: it's their tests with this one.
    async fn files_of_candidate(
        &self,
        repo: RepoId,
        branch: &str,
        commit: &ObjectId,
    ) -> Option<Vec<String>> {
        let target = RefName::branch(branch.as_bytes()).ok()?;
        let dir = self.repo_path(repo);
        let target = read(&self.runner, &dir, &target).await.ok().flatten()?;
        self.files_between(repo, &target, commit).await
    }

    /// Stops the runs that test a commit that won't land.
    pub(crate) async fn cancel_candidate_runs(&self, repo: RepoId, commit: &str) -> Result<()> {
        for run in db::unfinished_of(&self.pool, repo, commit, "merge_group").await? {
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            cancel(&mut tx, repo, &run, None).await?;
            tx.commit().await.map_err(ServiceError::internal)?;
        }
        Ok(())
    }
}

/// Asks a run, with its concurrency group, to stop. One that no runner works
/// on ends at once.
pub(crate) async fn cancel(
    tx: &mut sqlx::PgConnection,
    repo: RepoId,
    (run, group): &(RunId, Option<String>),
    by: Option<UserId>,
) -> Result<()> {
    // Whoever changes a group takes it before its runs.
    if let Some(group) = group {
        db::lock_group(&mut *tx, repo, group).await?;
    }
    let locked = db::lock(&mut *tx, *run).await?;
    let locked = locked.ok_or(ServiceError::NotFound)?;
    if db::request_cancel(&mut *tx, *run, by).await? {
        if locked.state == "running" {
            continue_later(&mut *tx, *run).await?;
        } else {
            end(&mut *tx, &locked, "cancelled", None).await?;
        }
    }
    Ok(())
}
