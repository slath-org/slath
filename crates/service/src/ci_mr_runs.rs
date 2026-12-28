// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting CI runs for merge requests. They run the head of a revision
//! with the workflows it has, in the repository that it goes into.

use slath_ci::github::{self, MergeRequest as Request, Side};
use slath_ci::start::starts;
use slath_core::authz::RepoState;
use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::merge_requests::{MergeRequest, Revision};
use slath_db::worker::JobError;
use slath_git::ObjectId;
use slath_git::browse;
use slath_workflow::event::{Event, Files};
use slath_workflow::expr::Object;
use slath_workflow::trigger::Activity;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::ci_runs::{Trigger, WORKFLOW_TRIGGER, asks_for_paths};
use crate::ci_trust::Standing;
use crate::ci_without::asks_for_tests;
use crate::error::{Result, ServiceError};
use crate::notifications::MrActivity;

/// What workflows can start on, of what people are told about a merge
/// request. They hear that it's ready only once its checks have passed,
/// which is too late for a workflow that is one of them.
pub(crate) fn activity_of(what: &MrActivity) -> Option<Activity> {
    Some(match what {
        MrActivity::Opened => Activity::Opened,
        MrActivity::Revision(_) => Activity::Synchronize,
        MrActivity::Reopened => Activity::Reopened,
        MrActivity::Closed | MrActivity::Merged => Activity::Closed,
        _ => return None,
    })
}

impl Services {
    /// Has the workflows of a merge request started. A failure is logged:
    /// it doesn't undo what happened to the merge request.
    pub(crate) async fn trigger_mr_workflows(
        &self,
        actor: Option<UserId>,
        id: MergeRequestId,
        activity: Activity,
    ) {
        if !self.config.ci.enabled {
            return;
        }
        // Not what the caller has: reopening may have taken over new commits.
        let m = match slath_db::merge_requests::get_by_id(&self.pool, id).await {
            Ok(Some(m)) => m,
            Ok(None) => return,
            Err(e) => {
                tracing::error!(error = %e, mr = %id, "reading a merge request for CI failed");
                return;
            }
        };
        // For CI it opens when a member takes it out of triage.
        if activity == Activity::Opened && m.attention == "triage" {
            return;
        }
        let revision = m.revisions;
        // It opens once, and each revision arrives once. The rest can
        // happen again to the same revision.
        let event = match activity {
            Activity::Opened | Activity::Synchronize => Uuid::nil(),
            _ => Uuid::now_v7(),
        };
        let key = format!("mr:{id}:{revision}:{}:{event}", activity.name());
        let payload = serde_json::json!({
            "mr_id": id.to_string(),
            "revision": revision,
            "activity": activity.name(),
            "actor_id": actor.map(|id| id.to_string()),
            "at": OffsetDateTime::now_utc().unix_timestamp_nanos().to_string(),
            "key": key,
        });
        let job = NewJob::new("default", WORKFLOW_TRIGGER, payload)
            .dedupe_key(format!("{WORKFLOW_TRIGGER}:{key}"));
        if let Err(e) = slath_db::jobs::enqueue(&self.pool, &job).await {
            tracing::error!(error = %e, mr = %id, "starting the workflows of a merge request failed");
        }
    }

    /// The `workflow.trigger` job of a merge request.
    pub(crate) async fn run_mr_trigger(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let Some(happened) = Happened::parse(&job.payload) else {
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        self.start_for_mr(happened)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))
    }

    async fn start_for_mr(&self, happened: Happened) -> Result<()> {
        let m = slath_db::merge_requests::get_by_id(&self.pool, happened.mr).await?;
        let Some(m) = m else {
            return Ok(());
        };
        // The newer revision has a job of its own.
        if happened.activity == Activity::Synchronize && m.revisions > happened.revision {
            return Ok(());
        }
        self.drop_outdated_runs(&m, happened.revision).await?;
        // They start once a member has accepted it.
        if m.attention == "triage" {
            return Ok(());
        }
        let Some(repo) = slath_db::repos::get(&self.pool, m.repo_id).await? else {
            return Ok(());
        };
        if repo.state != RepoState::Active {
            return Ok(());
        }
        let revisions = slath_db::merge_requests::revisions(&self.pool, m.id).await?;
        let revision = revisions.iter().find(|r| r.seq == happened.revision);
        let Some(revision) = revision else {
            return Ok(());
        };
        let dir = self.repo_path(repo.id);
        let head = revision.head_oid.as_bytes();
        let commit = browse::resolve_commit(&self.runner, &dir, head).await;
        let Some(commit) = commit.map_err(ServiceError::internal)? else {
            return Ok(());
        };
        let files = self.workflow_files(&repo, &commit).await?;
        if files.is_empty() {
            return Ok(());
        }
        let changed = if asks_for_paths(&files) {
            self.files_of_revision(&m, revision, &commit).await
        } else {
            None
        };
        let affected = self.affected(&repo, &files, changed.as_deref()).await?;
        let changed_tests = if asks_for_tests(&files) {
            let files = self.changed_tests(&repo, revision).await?;
            files.map(|files| self.names_of_tests(&files))
        } else {
            None
        };
        let standing = match m.source_repo_id {
            Some(source) => {
                let source = (source, m.source_ref.as_slice());
                self.standing_of_head(&repo, source, &revision.head_oid)
                    .await?
            }
            None => Standing::External,
        };
        let standing = match self.vouched_for(&repo, m.id, commit.as_str()).await? {
            Some(by) if standing.is_external() => Standing::Trusted(vec![by]),
            _ => standing,
        };

        let options = self.workflow_options();
        let (activity, target) = (happened.activity, m.target_branch.clone());
        let find = move || {
            let changed: Option<Vec<&str>> = changed
                .as_ref()
                .map(|files| files.iter().map(String::as_str).collect());
            let event = Event::MergeRequest {
                activity,
                target: &target,
                files: changed.as_deref().map_or(Files::Unknown, Files::Known),
            };
            starts(files, &options, &event)
        };
        let started = self.render_document(find).await?;
        if started.is_empty() {
            return Ok(());
        }
        let server = self.web_base();
        let id = repo.id.to_string();
        let actor = self.ci_actor(happened.actor).await?;
        let source = self.mr_source_name(&m).await?.unwrap_or_default();
        let github = Request {
            place: github::Place {
                server: &server,
                owner: &repo.namespace,
                repository: &repo.name,
                id: &id,
                default_branch: &repo.default_branch,
                actor: &actor,
            },
            activity,
            number: m.number,
            title: &m.title,
            author: m.author.as_deref().unwrap_or_default(),
            is_draft: m.draft,
            is_merged: m.state == "merged",
            head: Side {
                branch: &m.source_branch(),
                commit: commit.as_str(),
                repository: &source,
            },
            base: Side {
                branch: &m.target_branch,
                commit: &revision.base_oid,
                repository: &format!("{}/{}", repo.namespace, repo.name),
            },
        }
        .context();
        let head_ref = github::head_ref(m.number);
        let trigger = Trigger {
            repo: &repo,
            key: happened.key,
            event: "pull_request",
            commit: &commit,
            ref_name: head_ref.as_bytes(),
            at: happened.at,
            actor: happened.actor,
            mr: Some((*m.id.as_uuid(), revision.seq)),
            is_by_known_author: standing.is_external()
                && self.is_by_known_author(&m, revision).await?,
            standing,
            github,
            inputs: Object::default(),
            changed_tests,
            affected,
        };
        self.start_all(&trigger, started).await
    }

    /// The files that a revision changes, if they can be told.
    async fn files_of_revision(
        &self,
        m: &MergeRequest,
        revision: &Revision,
        commit: &ObjectId,
    ) -> Option<Vec<String>> {
        let base = ObjectId::parse(revision.merge_base_oid.as_deref()?).ok()?;
        self.files_between(m.repo_id, &base, commit).await
    }

    /// The files that differ between two commits, if they can be told.
    pub(crate) async fn files_between(
        &self,
        repo: RepoId,
        base: &ObjectId,
        commit: &ObjectId,
    ) -> Option<Vec<String>> {
        let dir = self.repo_path(repo);
        match browse::changed_paths(&self.runner, &dir, Some(base), commit).await {
            Ok(paths) => {
                let text = |path: &Vec<u8>| String::from_utf8_lossy(path).into_owned();
                Some(paths.iter().map(text).collect())
            }
            Err(e) => {
                tracing::warn!(error = %e, repo = %repo, "listing the changed files failed");
                None
            }
        }
    }
}

/// What a job knows about what happened.
struct Happened {
    mr: MergeRequestId,
    revision: i32,
    activity: Activity,
    actor: Option<UserId>,
    at: OffsetDateTime,
    key: String,
}

impl Happened {
    fn parse(payload: &serde_json::Value) -> Option<Self> {
        let text = |key| payload.get(key).and_then(serde_json::Value::as_str);
        let revision = payload.get("revision")?.as_i64()?;
        let at = text("at")?.parse().ok()?;
        Some(Self {
            mr: text("mr_id")?.parse().ok()?,
            revision: i32::try_from(revision).ok()?,
            activity: Activity::named(text("activity")?)?,
            actor: text("actor_id").and_then(|id| id.parse().ok()),
            at: OffsetDateTime::from_unix_timestamp_nanos(at).ok()?,
            key: text("key")?.to_owned(),
        })
    }
}
