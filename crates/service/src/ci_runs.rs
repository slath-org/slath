// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting CI runs. A push hands each branch and tag that it moved to a
//! job of its own, so that a problem with a workflow never holds up merge
//! requests. Nothing of a repository runs here: its files are only read.

use std::collections::BTreeMap;

use slath_ci::github;
use slath_ci::progress::{Next, Progress};
use slath_ci::start::{File, Start, starts};
use slath_core::authz::{RepoState, Role, UserKind};
use slath_core::ids::{RepoId, RunId, UserId};
use slath_db::ci_runs::{self as db, NewFileJob, NewJob, NewRun};
use slath_db::jobs::LeasedJob;
use slath_db::repos::Repo;
use slath_db::worker::JobError;
use slath_git::args::RepoPath;
use slath_git::browse::{self, PathObject};
use slath_git::ipc::RefUpdate;
use slath_git::object::{Blob, EntryKind};
use slath_git::refs::{MR_BRANCH_PREFIX, ci_run_pin, update_cas};
use slath_git::{ObjectId, ObjectReader};
use slath_workflow::event::{Event, Files};
use slath_workflow::expr::{Object, Value};
use slath_workflow::plan::{Outcome, RunState};
use slath_workflow::{DIRECTORY, MAX_FILES, is_workflow_file, yaml};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::error::{Result, ServiceError};

/// Starts the workflows of one branch or tag that a push moved.
pub const WORKFLOW_TRIGGER: &str = "workflow.trigger";

/// How long a job may take that doesn't say so itself, as on GitHub.
const TIMEOUT_MINUTES: i32 = 360;

const ZERO: &str = "0000000000000000000000000000000000000000";

impl Services {
    /// Has the workflows of what a push moved started. Repeating it has no
    /// further effect.
    pub(crate) async fn trigger_workflows(
        &self,
        repo: RepoId,
        push: Uuid,
        updates: &[RefUpdate],
    ) -> Result<()> {
        if !self.config.ci.enabled {
            return Ok(());
        }
        let mut moved: Vec<(usize, &RefUpdate)> = updates
            .iter()
            .enumerate()
            .filter(|(_, update)| update.new != ZERO && starts_workflows(&update.name))
            .collect();
        if moved.len() > self.config.limits.ci_refs_per_push {
            let Some(repo) = slath_db::repos::get(&self.pool, repo).await? else {
                return Ok(());
            };
            let default = format!("refs/heads/{}", repo.default_branch);
            moved.retain(|(_, update)| update.name == default.as_bytes());
        }
        for (index, _) in moved {
            let payload = serde_json::json!({
                "repo_id": repo.to_string(),
                "push_id": push.to_string(),
                "update": index,
            });
            let job = slath_db::jobs::NewJob::new("default", WORKFLOW_TRIGGER, payload)
                .dedupe_key(format!("{WORKFLOW_TRIGGER}:{push}:{index}"));
            slath_db::jobs::enqueue(&self.pool, &job).await?;
        }
        Ok(())
    }

    /// The `workflow.trigger` job.
    pub(crate) async fn run_workflow_trigger(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo: Option<RepoId> = text("repo_id").and_then(|id| id.parse().ok());
        let push: Option<Uuid> = text("push_id").and_then(|id| id.parse().ok());
        let index = job
            .payload
            .get("update")
            .and_then(serde_json::Value::as_u64);
        let index = index.and_then(|index| usize::try_from(index).ok());
        let (Some(repo), Some(push), Some(index)) = (repo, push, index) else {
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        self.start_for_push(repo, push, index)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))
    }

    async fn start_for_push(&self, repo: RepoId, push: Uuid, index: usize) -> Result<()> {
        let Some(repo) = slath_db::repos::get(&self.pool, repo).await? else {
            return Ok(());
        };
        let Some((pusher, updates)) = slath_db::refs::push_updates(&self.pool, push).await? else {
            return Ok(());
        };
        let pushed_at = slath_db::refs::pushed_at(&self.pool, push).await?;
        let (Some(update), Some(pushed_at)) = (updates.get(index), pushed_at) else {
            return Ok(());
        };
        // Workflows can't filter names that aren't text.
        let Ok(full_ref) = std::str::from_utf8(&update.name) else {
            return Ok(());
        };
        if repo.state != RepoState::Active {
            return Ok(());
        }
        let dir = self.repo_path(repo.id);
        // A tag may point to something else than a commit.
        let commit = browse::resolve_commit(&self.runner, &dir, update.new.as_bytes());
        let Some(commit) = commit.await.map_err(ServiceError::internal)? else {
            return Ok(());
        };
        let files = self.workflow_files(&repo, &commit).await?;
        if files.is_empty() {
            return Ok(());
        }
        let changed = self.changed_files(&repo, update, &commit, &files).await;
        let (trust, actor) = self.trust_of_push(&repo, pusher).await?;

        let options = self.workflow_options();
        let full_ref = full_ref.to_owned();
        let started = {
            let full_ref = full_ref.clone();
            let find = move || {
                let changed: Option<Vec<&str>> = changed
                    .as_ref()
                    .map(|files| files.iter().map(String::as_str).collect());
                let files_of = changed.as_deref().map_or(Files::Unknown, Files::Known);
                let event = match full_ref.strip_prefix("refs/tags/") {
                    Some(name) => Event::PushedTag { name },
                    None => Event::PushedBranch {
                        name: full_ref.strip_prefix("refs/heads/").unwrap_or(&full_ref),
                        files: files_of,
                    },
                };
                starts(files, &options, &event)
            };
            self.render_document(find).await?
        };
        let server = self.web_base();
        let github = github::Push {
            server: &server,
            owner: &repo.namespace,
            repository: &repo.name,
            default_branch: &repo.default_branch,
            full_ref: &full_ref,
            before: &update.old,
            after: &update.new,
            commit: commit.as_str(),
            actor: &actor,
        }
        .context();
        let trigger = Trigger {
            repo: &repo,
            key: format!("push:{push}:{index}"),
            commit: &commit,
            ref_name: &update.name,
            at: pushed_at,
            actor: pusher,
            trust,
            github,
        };
        for start in started {
            self.start_run(&trigger, start).await?;
        }
        Ok(())
    }

    /// The workflow files of a commit. Links aren't followed: they could
    /// name a file outside the directory.
    async fn workflow_files(&self, repo: &Repo, commit: &ObjectId) -> Result<Vec<File>> {
        let internal = |e: slath_git::GitError| ServiceError::internal(e);
        let mut reader = ObjectReader::open(&self.runner, &self.repo_path(repo.id))
            .await
            .map_err(internal)?;
        let path = RepoPath::parse(DIRECTORY).map_err(ServiceError::internal)?;
        let found = browse::lookup_path(&mut reader, commit, &path).await;
        let Some(PathObject::Tree(entries)) = found.map_err(internal)? else {
            return Ok(Vec::new());
        };
        let mut files = Vec::new();
        for entry in entries {
            let is_file = matches!(entry.kind(), EntryKind::File | EntryKind::Executable);
            let Ok(name) = std::str::from_utf8(&entry.name) else {
                continue;
            };
            if !is_file || !is_workflow_file(name) {
                continue;
            }
            let text = if files.len() < MAX_FILES {
                let blob = reader.read_blob(&entry.oid, yaml::MAX_BYTES).await;
                match blob.map_err(internal)? {
                    Blob::Data(data) => String::from_utf8(data)
                        .map_err(|_| "the file isn't text in UTF-8".to_owned()),
                    Blob::TooLarge { .. } => {
                        let most = yaml::MAX_BYTES / 1024;
                        Err(format!("the file is larger than {most} KiB"))
                    }
                }
            } else {
                Err(format!(
                    "a repository can't have more than {MAX_FILES} workflows"
                ))
            };
            let is_beyond = files.len() >= MAX_FILES;
            files.push(File {
                path: format!("{DIRECTORY}/{name}"),
                blob: entry.oid.as_str().to_owned(),
                text,
            });
            if is_beyond {
                break;
            }
        }
        Ok(files)
    }

    /// The files that a push changed, if a workflow asks for them and they
    /// can be told. A new branch is compared with the place where it left
    /// the default branch, or each one would start all workflows.
    async fn changed_files(
        &self,
        repo: &Repo,
        update: &RefUpdate,
        commit: &ObjectId,
        files: &[File],
    ) -> Option<Vec<String>> {
        let asks = |file: &File| file.text.as_ref().is_ok_and(|text| text.contains("paths"));
        if !files.iter().any(asks) {
            return None;
        }
        let dir = self.repo_path(repo.id);
        let before = ObjectId::parse(&update.old).ok()?;
        let changed = async {
            let before = if before.is_null() {
                let default = format!("refs/heads/{}", repo.default_branch);
                if update.name == default.as_bytes() {
                    return Ok(None);
                }
                let default = browse::resolve_commit(&self.runner, &dir, default.as_bytes());
                let Some(default) = default.await? else {
                    return Ok(None);
                };
                browse::merge_base(&self.runner, &dir, &default, commit).await?
            } else {
                Some(before)
            };
            let Some(before) = before else {
                return Ok(None);
            };
            let paths = browse::changed_paths(&self.runner, &dir, Some(&before), commit);
            paths.await.map(Some)
        };
        match changed.await {
            Ok(paths) => paths.map(|paths| {
                let text = |path: &Vec<u8>| String::from_utf8_lossy(path).into_owned();
                paths.iter().map(text).collect()
            }),
            Err::<_, slath_git::GitError>(e) => {
                tracing::warn!(error = %e, repo = %repo.id, "listing the files of a push failed");
                None
            }
        }
    }

    /// Whether a push runs with secrets, and who made it. Only people who
    /// may write now are trusted, and bots if the repository says so. A
    /// push by a deploy key or a deleted account isn't.
    async fn trust_of_push(
        &self,
        repo: &Repo,
        pusher: Option<UserId>,
    ) -> Result<(&'static str, String)> {
        const EXTERNAL: &str = "external";
        let user = match pusher {
            Some(id) => slath_db::users::get(&self.pool, id).await?,
            None => None,
        };
        let Some(user) = user else {
            return Ok((EXTERNAL, String::new()));
        };
        let subject = crate::notifications::user_subject(user.id, &user);
        let role = self.effective_role(&subject, repo).await?;
        let may_write = role.is_some_and(|role| role >= Role::Write);
        let is_trusted = may_write
            && (user.kind == UserKind::Human || db::trusts_bots(&self.pool, repo.id).await?);
        Ok((if is_trusted { "trusted" } else { EXTERNAL }, user.name))
    }

    /// Creates a run, unless this trigger has already created it, and
    /// queues its first jobs if it may run.
    async fn start_run(&self, trigger: &Trigger<'_>, start: Start) -> Result<()> {
        let mut contexts: BTreeMap<String, Value> = BTreeMap::new();
        contexts.insert("github".to_owned(), trigger.github.clone().into());
        contexts.insert("inputs".to_owned(), Object::default().into());
        contexts.insert("vars".to_owned(), Object::default().into());
        let stored = serde_json::to_value(&contexts).map_err(ServiceError::internal)?;
        let state = match (&start.workflow, trigger.trust) {
            (Err(_), _) => "error",
            (Ok(_), "trusted") => "waiting",
            (Ok(_), _) => "awaiting_approval",
        };
        let jobs = start.workflow.as_ref().map(|w| w.jobs.as_slice());
        let jobs: Vec<NewFileJob<'_>> = jobs
            .unwrap_or_default()
            .iter()
            .map(|job| NewFileJob {
                key: &job.id,
                needs: &job.needs,
            })
            .collect();
        let new = NewRun {
            repo_id: trigger.repo.id,
            trigger_key: &trigger.key,
            workflow_path: &start.path,
            workflow_name: &start.name,
            workflow_blob_oid: &start.blob,
            commit_oid: trigger.commit.as_str(),
            ref_name: trigger.ref_name,
            event: "push",
            triggered_at: trigger.at,
            actor_id: trigger.actor,
            mr: None,
            trust: trigger.trust,
            contexts: &stored,
            state,
            error: start.workflow.as_ref().err().map(String::as_str),
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some((run, number)) = db::insert(&mut tx, &new, &jobs).await? else {
            return Ok(());
        };
        if state == "waiting"
            && let Ok(workflow) = &start.workflow
        {
            let mut github = trigger.github.clone();
            github::of_run(&mut github, &start.name, &run.to_string(), number);
            // `slath` is another name for the same.
            contexts.insert("slath".to_owned(), github.clone().into());
            contexts.insert("github".to_owned(), github.into());
            let mut progress = Progress {
                state: RunState {
                    contexts,
                    ..RunState::default()
                },
                ..Progress::default()
            };
            let server = self.web_base();
            let url = |repository: &str| format!("{server}/{repository}.git");
            let decide = || progress.advance(workflow, &start.name, url);
            let decided = self.render_in_place(decide).await?;
            for (key, next) in decided {
                store(&mut tx, run, &key, next).await?;
            }
            // For example if the conditions of all jobs don't hold.
            if let Some(outcome) = progress.outcome(workflow) {
                db::finish(&mut tx, run, run_state(outcome), None).await?;
            }
        }
        // Before the run is there for others, so that it always finds its
        // commit. If the transaction fails, the job tries again, and the
        // ref of the run that never was is removed with the old ones.
        let dir = self.repo_path(trigger.repo.id);
        update_cas(
            &self.runner,
            &dir,
            &ci_run_pin(run),
            Some(trigger.commit),
            None,
        )
        .await
        .map_err(ServiceError::internal)?;
        tx.commit().await.map_err(ServiceError::internal)
    }
}

/// What all runs that one event starts have in common.
struct Trigger<'a> {
    repo: &'a Repo,
    key: String,
    commit: &'a ObjectId,
    ref_name: &'a [u8],
    at: OffsetDateTime,
    actor: Option<UserId>,
    trust: &'static str,
    github: Object,
}

/// Branches and tags do, but not the branches that show the merge requests
/// of forks: a maintainer who pushes there would run foreign code as their
/// own, with the repository's secrets.
fn starts_workflows(name: &[u8]) -> bool {
    (name.starts_with(b"refs/heads/") && !name.starts_with(MR_BRANCH_PREFIX))
        || name.starts_with(b"refs/tags/")
}

/// Writes down what was decided about a job of the file.
async fn store(tx: &mut sqlx::PgConnection, run: RunId, key: &str, next: Next) -> Result<()> {
    let none = serde_json::json!({});
    match next {
        Next::Queue {
            jobs,
            fail_fast,
            max_parallel,
        } => {
            let jobs = jobs.into_iter().map(|job| {
                let planned = job.planned;
                Ok(NewJob {
                    id: Uuid::now_v7(),
                    name: planned.name,
                    context: job.context,
                    labels: planned.labels,
                    payload: serde_json::to_value(&job.payload)?,
                    matrix: Some(serde_json::to_value(&planned.matrix)?),
                    strategy: serde_json::to_value(&planned.strategy)?,
                    continue_on_error: planned.continue_on_error,
                    timeout_minutes: planned.timeout_minutes.map_or(TIMEOUT_MINUTES, count),
                    concurrency_group: planned.concurrency.map(|group| group.name),
                })
            });
            let jobs: serde_json::Result<Vec<NewJob>> = jobs.collect();
            let jobs = jobs.map_err(ServiceError::internal)?;
            let limits = (fail_fast, max_parallel.map(count));
            db::queue(tx, run, key, limits, &jobs).await?;
        }
        Next::Skip => {
            let outcome = Outcome::Skipped.name();
            db::finish_file_job(tx, run, key, outcome, &none, None).await?;
        }
        Next::Fail(why) => {
            let outcome = Outcome::Failure.name();
            db::finish_file_job(tx, run, key, outcome, &none, Some(&why)).await?;
        }
    }
    Ok(())
}

/// What a run is called that ended like this. One without any job that
/// ran had nothing to complain about.
fn run_state(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Success | Outcome::Skipped => "success",
        Outcome::Failure => "failure",
        Outcome::Cancelled => "cancelled",
    }
}

fn count(n: u32) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_code_never_runs_as_a_push() {
        assert!(starts_workflows(b"refs/heads/main"));
        assert!(starts_workflows(b"refs/tags/v1"));
        assert!(starts_workflows(b"refs/heads/mrs"));
        for name in [
            &b"refs/heads/mr/7"[..],
            b"refs/merge-requests/7/head",
            b"refs/slath/mr/x/r1",
            b"refs/notes/commits",
        ] {
            assert!(!starts_workflows(name));
        }
    }
}
