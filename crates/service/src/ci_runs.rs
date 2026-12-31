// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting CI runs. A push hands each branch and tag that it moved to a
//! job of its own, so that a problem with a workflow never holds up merge
//! requests. Nothing of a repository runs here: its files are only read.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use slath_ci::context::file_context;
use slath_ci::github;
use slath_ci::group::{Other, Place, arrive};
use slath_ci::own::{Affected, own, slath};
use slath_ci::progress::{Next, Passed, Progress, Skipped, TIMEOUT_MINUTES};
use slath_ci::settle::{Ended, settle};
use slath_ci::start::{File, Start, starts, workflow};
use slath_ci::without;
use slath_core::authz::RepoState;
use slath_core::ids::{RepoId, RunId, UserId};
use slath_db::ci_runs::{self as db, NewFileJob, NewJob, NewRun, Open, Run, RunnerJob};
use slath_db::ci_without::with_change;
use slath_db::jobs::LeasedJob;
use slath_db::repos::Repo;
use slath_db::statuses::{CiStatus, StatusRun};
use slath_db::worker::JobError;
use slath_git::args::RefName;
use slath_git::browse;
use slath_git::ipc::RefUpdate;
use slath_git::object::Blob;
use slath_git::refs::{MR_BRANCH_PREFIX, ci_run_pin, read, update_cas};
use slath_git::{GitError, ObjectId, ObjectReader};
use slath_workflow::event::{Event, Files};
use slath_workflow::expr::{Object, Value};
use slath_workflow::job::{Job, MAX_JOBS};
use slath_workflow::plan::{Finished, Outcome, RunState};
use slath_workflow::{Workflow, yaml};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::ci_job_groups::look_later;
use crate::ci_trust::Standing;
use crate::ci_without::{ChangedTests, has_to_fail, look_without_change};
use crate::error::{Result, ServiceError};
use crate::statuses::can_pass;

/// Starts the workflows of one branch or tag that a push moved.
pub const WORKFLOW_TRIGGER: &str = "workflow.trigger";

/// Takes a run further after something it waited for has happened.
pub const WORKFLOW_CONTINUE: &str = "workflow.continue";

/// Why a job doesn't run: the event leaves out its workflow,
const LEFT_OUT: &str = "Nothing that it's for has changed";
/// its condition doesn't hold,
const NOT_MEANT: &str = "Its `if` doesn't hold";
/// it's only for what comes after a job that didn't run,
const AFTER_SKIPPED: &str = "A job that it needs was skipped";
/// or, by default, a job before it failed or was cancelled.
const AFTER_FAILURE: &str = "A job that it needs hasn't succeeded";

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
        if !self.config.ci.enabled || slath_db::refs::is_by_job(&self.pool, push).await? {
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
        if job.payload.get("mr_id").is_some() {
            return self.run_mr_trigger(job).await;
        }
        if job.payload.get("candidate").is_some() {
            return self.run_queue_trigger(job).await;
        }
        if job.payload.get("schedules").is_some() {
            return self.run_schedule_trigger(job).await;
        }
        if job.payload.get("without_change_of").is_some() {
            return self.run_without_trigger(job).await;
        }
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
        if full_ref.strip_prefix("refs/heads/") == Some(&repo.default_branch) {
            let mentions = |file: &File| file.text.as_ref().is_ok_and(|t| t.contains("schedule"));
            if files.iter().any(mentions)
                || slath_db::ci_schedules::has_any(&self.pool, repo.id).await?
            {
                self.read_schedules(&repo).await?;
            }
        }
        if files.is_empty() {
            return Ok(());
        }
        db::note_workflows(&self.pool, repo.id).await?;
        let changed = self.changed_files(&repo, update, &commit, &files).await;
        let affected = self.affected(&repo, &files, changed.as_deref()).await?;
        let head = (repo.id, update.name.as_slice());
        let standing = self.standing_of_head(&repo, head, &update.new).await?;
        let actor = self.ci_actor(pusher).await?;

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
        // A run without its message is better than none.
        let head = browse::head_commit(&self.runner, &dir, &commit).await;
        let head = head.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading the commit of a push failed");
            None
        });
        let server = self.web_base();
        let id = repo.id.to_string();
        let github = github::Push {
            place: github::Place {
                server: &server,
                owner: &repo.namespace,
                repository: &repo.name,
                id: &id,
                default_branch: &repo.default_branch,
                actor: &actor,
            },
            full_ref: &full_ref,
            before: &update.old,
            after: &update.new,
            commit: commit.as_str(),
            head: head.as_ref().map(|head| github::Head {
                message: &head.message,
                time: &head.committed_at,
                author_name: &head.author_name,
                author_email: &head.author_email,
            }),
        }
        .context();
        let trigger = Trigger {
            repo: &repo,
            key: format!("push:{push}:{index}"),
            event: "push",
            commit: &commit,
            ref_name: &update.name,
            at: pushed_at,
            actor: pusher,
            mr: None,
            standing,
            is_by_known_author: false,
            github,
            inputs: Object::default(),
            changed_tests: None,
            affected,
        };
        self.start_all(&trigger, started).await
    }

    /// Starts the runs of an event, and reports what it leaves out.
    pub(crate) async fn start_all(&self, trigger: &Trigger<'_>, all: Vec<Start>) -> Result<()> {
        let mut left_out = Vec::new();
        for start in all {
            if !start.is_left_out {
                self.start_run(trigger, start).await?;
                continue;
            }
            // Whoever changes when a check runs could spare themselves the
            // check. People who may write need an approval for such a change.
            let is_excuse = start.is_changed && trigger.is_external();
            if let (Ok(workflow), false) = (start.workflow, is_excuse) {
                left_out.push((start.name, workflow));
            }
        }
        self.leave_out(trigger, left_out).await
    }

    /// Reports the jobs of workflows as skipped that aren't for any of the
    /// changed files, so that nobody waits for them. A large repository can
    /// have many of these for every push, so all are written at once.
    async fn leave_out(&self, trigger: &Trigger<'_>, all: Vec<(String, Workflow)>) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
        let contexts = with_slath(self.contexts_of_trigger(trigger).await?);
        let names = move || {
            let mut names = BTreeSet::new();
            for (name, workflow) in &all {
                let mut progress = Progress::default();
                progress.state.contexts.clone_from(&contexts);
                let jobs = workflow.jobs.iter();
                let skipped = jobs.flat_map(|job| progress.skipped(workflow, job, name));
                names.extend(skipped.take(MAX_JOBS));
            }
            names.into_iter().collect::<Vec<String>>()
        };
        let names = self.render_document(names).await?;
        let (repo, commit) = (trigger.repo.id, trigger.commit.as_str());
        let what = (commit, trigger.event);
        let new = slath_db::statuses::insert_left_out(&self.pool, repo, what, &names, LEFT_OUT);
        let skipped = new.await?.into_iter();
        let skipped: Vec<CiStatus> = skipped.map(|c| skipped_status(c, LEFT_OUT)).collect();
        self.announce(repo, (None, commit), &skipped).await
    }

    /// What expressions can read before a run has a number, as it's stored:
    /// `slath` has only what `github` doesn't.
    async fn contexts_of_trigger(&self, trigger: &Trigger<'_>) -> Result<BTreeMap<String, Value>> {
        let mut contexts: BTreeMap<String, Value> = BTreeMap::new();
        contexts.insert("github".to_owned(), trigger.github.clone().into());
        contexts.insert("inputs".to_owned(), trigger.inputs.clone().into());
        let tests = trigger.changed_tests.as_ref();
        let tests = tests.map_or(&[][..], |tests| tests.names.as_slice());
        let own = own(false, tests, trigger.affected.as_ref());
        contexts.insert("slath".to_owned(), own.into());
        let (repo, is_external) = (trigger.repo.id, trigger.is_external());
        let vars = slath_db::ci_values::variables_for(&self.pool, repo, is_external).await?;
        let vars = vars.into_iter().map(|(name, value)| (name, value.into()));
        contexts.insert("vars".to_owned(), vars.collect::<Object>().into());
        Ok(contexts)
    }

    /// The files that a push changed, if a workflow asks for them and they
    /// can be told. A new branch is compared with the place where it left
    /// the default branch, or each one would start all workflows. A tag has
    /// nothing to compare with.
    async fn changed_files(
        &self,
        repo: &Repo,
        update: &RefUpdate,
        commit: &ObjectId,
        files: &[File],
    ) -> Option<Vec<String>> {
        if !asks_for_paths(files) || update.name.starts_with(b"refs/tags/") {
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
                let default = RefName::parse(default).map_err(GitError::InvalidArgument)?;
                let Some(default) = read(&self.runner, &dir, &default).await? else {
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
            Err::<_, GitError>(e) => {
                tracing::warn!(error = %e, repo = %repo.id, "listing the files of a push failed");
                None
            }
        }
    }

    /// Creates a run, unless this trigger has already created it, and
    /// queues its first jobs if it may run. Returns the number of a new one.
    pub(crate) async fn start_run(
        &self,
        trigger: &Trigger<'_>,
        start: Start,
    ) -> Result<Option<i32>> {
        let contexts = self.contexts_of_trigger(trigger).await?;
        let stored = serde_json::to_value(&contexts).map_err(ServiceError::internal)?;
        let contexts = with_slath(contexts);
        let approval = self.approval_of(trigger).await?;
        // An approval counts for more than the setting for bots.
        let isolated_for = match approval {
            None => trigger.standing.isolated_for(),
            Some(_) => None,
        };
        let withheld = match isolated_for {
            Some(_) => slath_ci::preview::of(&start, &contexts).secrets(),
            None => Vec::new(),
        };
        let isolated_for = isolated_for.filter(|_| withheld.is_empty());
        let needs_approval = trigger.is_external() && approval.is_none() && isolated_for.is_none();
        let state = match &start.workflow {
            Err(_) => "error",
            Ok(_) if needs_approval => "awaiting_approval",
            Ok(_) => "waiting",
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
            event: trigger.event,
            triggered_at: trigger.at,
            actor_id: trigger.actor,
            mr: trigger.mr,
            vouched_by: trigger.standing.vouched_by(),
            approval,
            isolated_for,
            withheld_secrets: &withheld,
            contexts: &stored,
            changed_tests: trigger.changed_tests.as_ref().map(|tests| tests.count),
            state,
            error: start.workflow.as_ref().err().map(String::as_str),
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some((run, number)) = db::insert(&mut tx, &new, &jobs).await? else {
            return Ok(None);
        };
        let reported = match &start.workflow {
            Ok(workflow) if state == "waiting" => match db::lock(&mut tx, run).await? {
                Some(run) => self.enter(&mut tx, &run, workflow).await?,
                None => Vec::new(),
            },
            Ok(_) => Vec::new(),
            Err(why) => {
                let statuses = vec![problem(file_context(&start.path), why)];
                slath_db::statuses::insert_ci(&mut tx, run, &statuses).await?;
                statuses
            }
        };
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
        tx.commit().await.map_err(ServiceError::internal)?;
        self.ci_news.spread();
        let commit = trigger.commit.as_str();
        self.announce(trigger.repo.id, (Some(number), commit), &reported)
            .await?;
        Ok(Some(number))
    }

    /// Starts a run that may run, as soon as its group has room.
    pub(crate) async fn enter(
        &self,
        tx: &mut sqlx::PgConnection,
        run: &Run,
        workflow: &Workflow,
    ) -> Result<Vec<CiStatus>> {
        match self.arrive(tx, run, workflow).await? {
            Arrived::Runs => self.go_on(tx, run, workflow).await,
            Arrived::Waits => Ok(Vec::new()),
            Arrived::Fails(why) => fail(tx, run, &why).await,
        }
    }

    /// Puts a run that may run into the group that its workflow names, if
    /// it names one. The caller holds no run that is in a group already,
    /// since the group has to be held first.
    async fn arrive(
        &self,
        tx: &mut sqlx::PgConnection,
        run: &Run,
        workflow: &Workflow,
    ) -> Result<Arrived> {
        let state = state_of(run)?;
        let group = match self.render_in_place(|| workflow.group(&state)).await? {
            // The one with the change may still run, and mustn't be stopped.
            Ok(Some(mut group)) if run.without_change_of.is_some() => {
                group.name.push_str(" without the change");
                group
            }
            Ok(Some(group)) => group,
            Ok(None) => {
                db::start(tx, run.id).await?;
                return Ok(Arrived::Runs);
            }
            Err(e) => return Ok(Arrived::Fails(e.message)),
        };
        db::lock_group(tx, run.repo_id, &group.name).await?;
        let others: Vec<Other<RunId>> = db::others_in_group(&mut *tx, run.id, &group.name)
            .await?
            .iter()
            .map(|other| Other {
                id: other.id,
                is_running: other.state == "running",
                is_newer: other.is_newer,
            })
            .collect();
        let arrival = arrive(&others, group.cancel_in_progress);
        for replaced in arrival.replaced {
            db::finish(tx, replaced, "cancelled", Some(SUPERSEDED)).await?;
            let with_change = with_change(&mut *tx, replaced).await?;
            tell_with_change(tx, with_change).await?;
        }
        if arrival.place == Place::Superseded {
            db::finish(tx, run.id, "cancelled", Some(SUPERSEDED)).await?;
            tell_with_change(tx, run.without_change_of).await?;
        }
        db::join_group(&mut *tx, run.id, &group.name).await?;
        for stopped in arrival.stopped {
            if db::request_cancel(tx, stopped, None).await? {
                continue_later(tx, stopped).await?;
            }
        }
        if arrival.place != Place::Runs {
            return Ok(Arrived::Waits);
        }
        db::start(tx, run.id).await?;
        Ok(Arrived::Runs)
    }

    /// The `workflow.continue` job.
    pub(crate) async fn run_workflow_continue(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let run = job
            .payload
            .get("run_id")
            .and_then(serde_json::Value::as_str);
        let Some(run) = run.and_then(|id| id.parse().ok()) else {
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        self.continue_run(run)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))
    }

    /// Takes a run as far as it gets now: starts it if its group is free,
    /// and queues what the jobs that have ended make possible. Repeating it
    /// has no further effect.
    async fn continue_run(&self, id: RunId) -> Result<()> {
        let Some(open) = db::open(&self.pool, id).await? else {
            return self.follow_without_change(id).await;
        };
        let mut workflow = self.workflow_of(&open).await?;
        if let (true, Ok(workflow)) = (open.is_without_change, &mut workflow) {
            let has = db::file_jobs(&self.pool, id).await?;
            let is_of_run = |job: &Job| has.iter().any(|of_run| of_run.key == job.id);
            workflow.jobs.retain(is_of_run);
        }
        let vouch = self.vouch_for(&open).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if let Some(group) = &open.concurrency_group {
            db::lock_group(&mut tx, open.repo_id, group).await?;
        }
        let Some(run) = db::lock(&mut tx, id).await? else {
            return Ok(());
        };
        if let Some(vouch) = vouch
            && let Some(reported) = self.change_sides(&mut tx, &run, vouch).await?
        {
            tx.commit().await.map_err(ServiceError::internal)?;
            self.ci_news.spread();
            let of = (Some(run.number), run.commit_oid.as_str());
            return self.announce(run.repo_id, of, &reported).await;
        }
        let has_arrived = match (run.state.as_str(), &run.concurrency_group) {
            ("running", _) => true,
            ("waiting", Some(group)) => {
                let others = db::others_in_group(&mut *tx, id, group).await?;
                // When that one ends, this one gets its turn.
                if others.iter().any(|other| other.state == "running") {
                    return Ok(());
                }
                db::start(&mut *tx, id).await?;
                true
            }
            // It has just been approved.
            ("waiting", None) => false,
            _ => return Ok(()),
        };
        let reported = match workflow {
            Ok(workflow) if has_arrived => self.go_on(&mut tx, &run, &workflow).await?,
            Ok(workflow) => self.enter(&mut tx, &run, &workflow).await?,
            // It was fine when the run started, but Slath has changed since.
            Err(why) => fail(&mut tx, &run, &why).await?,
        };
        tx.commit().await.map_err(ServiceError::internal)?;
        self.ci_news.spread();
        if run.without_change_of.is_some() {
            return Ok(());
        }
        self.announce(run.repo_id, (Some(run.number), &run.commit_oid), &reported)
            .await
    }

    /// Wakes runs that would stay open forever, since the job that was to
    /// take them further failed too often, for example while the disk was
    /// full. Run periodically; returns how many there were.
    pub async fn wake_stuck_runs(&self) -> Result<usize> {
        if !self.config.ci.enabled {
            return Ok(0);
        }
        // Anything younger may still be on its way.
        let before = OffsetDateTime::now_utc() - time::Duration::minutes(10);
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let stuck = db::stuck(&mut *tx, before, 500).await?;
        for run in &stuck {
            continue_later(&mut tx, *run).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(stuck.len())
    }

    /// Tells those who wait for statuses about new ones of a run.
    pub(crate) async fn announce(
        &self,
        repo: RepoId,
        (number, commit): (Option<i32>, &str),
        statuses: &[CiStatus],
    ) -> Result<()> {
        if statuses.is_empty() {
            return Ok(());
        }
        if statuses.iter().any(|status| status.state != "pending") {
            self.wake_queues_of(repo, commit).await;
        }
        if statuses.iter().any(|status| can_pass(&status.state)) {
            self.queue_auto_merges_in(repo).await;
            self.queue_attention_in(repo).await;
        }
        // Asked once, not for each status.
        if !self.has_webhook_for(repo, "status").await? {
            return Ok(());
        }
        let Some(repo) = slath_db::repos::get(&self.pool, repo).await? else {
            return Ok(());
        };
        let (web, name) = (self.web_base(), format!("{}/{}", repo.namespace, repo.name));
        let api_url = format!("{web}/api/v1/repos/{name}/commits/{commit}/statuses");
        for status in statuses {
            let page = number.map(|number| {
                let job = status.job.clone();
                format!("{web}/{name}{}", StatusRun { number, job }.path())
            });
            let object = serde_json::json!({"status": {
                "commit": commit,
                "context": status.context,
                "state": status.state,
                "description": status.description,
                "untrusted_content": true,
                "origin": slath_core::origin::CODE,
                "target_url": page,
                "annotations": [],
                "api_url": api_url,
            }});
            let event = ("status", Some(status.state.as_str()));
            let needs = crate::webhooks::Needs::Repo;
            self.emit_webhook(repo.id, None, event, needs, object).await;
        }
        Ok(())
    }

    /// The workflow of a run, or what's wrong with its file.
    pub(crate) async fn workflow_of(
        &self,
        run: &Open,
    ) -> Result<std::result::Result<Workflow, String>> {
        let internal = |e: slath_git::GitError| ServiceError::internal(e);
        let mut reader = ObjectReader::open(&self.runner, &self.repo_path(run.repo_id))
            .await
            .map_err(internal)?;
        let blob = ObjectId::parse(&run.workflow_blob_oid).map_err(ServiceError::internal)?;
        let blob = reader.read_blob(&blob, yaml::MAX_BYTES).await;
        let Blob::Data(text) = blob.map_err(internal)? else {
            return Ok(Err("the file is too large".to_owned()));
        };
        let options = self.workflow_options();
        let read = move || workflow(&String::from_utf8_lossy(&text), &options);
        self.render_document(read).await
    }

    /// Records how jobs ended, queues those that are ready now, and ends
    /// the run if nothing is left. Returns the statuses that this changed.
    /// The caller holds the run and its group.
    async fn go_on(
        &self,
        tx: &mut sqlx::PgConnection,
        run: &Run,
        workflow: &Workflow,
    ) -> Result<Vec<CiStatus>> {
        let mut progress = settle_jobs(tx, run).await?;
        let with_passed: HashSet<String> = progress.passed.keys().cloned().collect();
        let decide = || progress.advance(workflow, &run.workflow_name);
        let decided = self.render_in_place(decide).await?;
        let mut statuses = Vec::new();
        for (key, next) in decided {
            let is_proof = run.changed_tests.is_some() && has_to_fail(workflow, &key);
            match &next {
                Next::Fail { context, why } => {
                    statuses.push(problem(context.clone(), why));
                    if is_proof {
                        statuses.push(problem(without::context(context), why));
                    }
                }
                Next::Skip { contexts, why } => {
                    let why = match why {
                        Skipped::Condition => NOT_MEANT,
                        Skipped::Before => AFTER_SKIPPED,
                        Skipped::Failure => AFTER_FAILURE,
                    };
                    let proofs = contexts.iter().filter(|_| is_proof);
                    let proofs = proofs.map(|c| without::context(c));
                    let contexts = contexts.iter().cloned().chain(proofs);
                    statuses.extend(contexts.map(|c| skipped_status(c, why)));
                }
                Next::Queue { .. } | Next::Cancel => {}
            }
            if with_passed.contains(&key) {
                let still = match &next {
                    Next::Queue { passed, .. } => Some(positions(passed)),
                    Next::Cancel => None,
                    Next::Skip { .. } | Next::Fail { .. } => Some(Vec::new()),
                };
                if let Some(still) = still {
                    slath_db::ci_attempts::replace(tx, run.id, &key, &still).await?;
                }
            }
            store(tx, run.id, &key, next).await?;
        }
        slath_db::statuses::insert_ci(tx, run.id, &statuses).await?;
        look_later(tx, run.id).await?;
        // Also at the start, for example if no job's condition holds.
        if let Some(outcome) = progress.outcome(workflow) {
            end(tx, run, run_state(outcome), None).await?;
        }
        statuses.extend(slath_db::statuses::report_ci(tx, run.id).await?);
        statuses.extend(look_without_change(tx, run, workflow).await?);
        Ok(statuses)
    }
}

/// Records how jobs ended, and returns how far the run is. The caller holds
/// the run.
pub(crate) async fn settle_jobs(tx: &mut sqlx::PgConnection, run: &Run) -> Result<Progress> {
    let mut progress = Progress {
        state: state_of(run)?,
        ..Progress::default()
    };
    db::stop_failed_matrices(&mut *tx, run.id).await?;
    let mut handed_out: HashMap<String, Vec<RunnerJob>> = HashMap::new();
    for job in db::runner_jobs(&mut *tx, run.id).await? {
        progress.names.insert(job.name.clone());
        progress.contexts.insert(job.context.clone());
        handed_out.entry(job.key.clone()).or_default().push(job);
    }
    for job in db::file_jobs(&mut *tx, run.id).await? {
        progress.contexts.extend(job.context);
        let mut jobs = handed_out.remove(&job.key);
        let of_this = |jobs: &mut Vec<RunnerJob>| {
            let mut jobs = jobs.iter();
            jobs.any(|one| one.run_attempt == job.run_attempt)
        };
        // The rest of its matrix isn't planned yet.
        if job.outcome.is_none()
            && let Some(earlier) = jobs.take_if(|jobs| !of_this(jobs))
        {
            let passed = earlier.into_iter().map(passed_before).collect();
            progress.passed.insert(job.key.clone(), passed);
        }
        if jobs.is_some() {
            progress.queued.insert(job.key.clone());
        }
        let finished = match (&job.outcome, jobs) {
            (Some(outcome), _) => Finished {
                outcome: Outcome::parse(outcome),
                outputs: object(job.outputs)?,
            },
            (None, Some(jobs)) if jobs.iter().all(|job| job.is_finished) => {
                let ended = jobs.into_iter().map(|job| {
                    Ok(Ended {
                        state: job.state,
                        continue_on_error: job.continue_on_error,
                        outputs: object(job.outputs)?,
                    })
                });
                let finished = settle(ended.collect::<Result<Vec<Ended>>>()?);
                let outputs = Value::from(finished.outputs.clone());
                let outputs = serde_json::to_value(outputs).map_err(ServiceError::internal)?;
                let outcome = finished.outcome.name();
                db::finish_file_job(&mut *tx, run.id, &job.key, outcome, &outputs, None).await?;
                finished
            }
            _ => continue,
        };
        progress.state.finished.insert(job.key, finished);
    }
    Ok(progress)
}

/// Why a run was cancelled that nobody has cancelled.
const SUPERSEDED: &str = "A newer run of the same concurrency group took its place.";

enum Arrived {
    Runs,
    /// Or it's cancelled already, since there's a newer one.
    Waits,
    /// Its group can't be computed.
    Fails(String),
}

/// Ends a run that can't go on, with a status that says why. Jobs that no
/// runner has yet are cancelled.
async fn fail(tx: &mut sqlx::PgConnection, run: &Run, why: &str) -> Result<Vec<CiStatus>> {
    db::request_cancel(tx, run.id, None).await?;
    end(tx, run, "error", Some(why)).await?;
    let mut statuses = vec![problem(file_context(&run.workflow_path), why)];
    slath_db::statuses::insert_ci(tx, run.id, &statuses).await?;
    statuses.extend(slath_db::statuses::report_ci(tx, run.id).await?);
    Ok(statuses)
}

/// The status that says why something couldn't run.
fn problem(context: String, why: &str) -> CiStatus {
    const MOST: usize = 1000;
    // Problems of a file are lines; a status is a single one.
    let line = why.lines().collect::<Vec<_>>().join("; ");
    let line: String = line.replace(char::is_control, " ");
    let mut description: String = line.chars().take(MOST).collect();
    if line.chars().nth(MOST).is_some() {
        description.pop();
        description.push('…');
    }
    CiStatus {
        context,
        job: None,
        state: "error".to_owned(),
        description: Some(description),
        after_failure: false,
    }
}

/// The status of a job that doesn't run, for one of the reasons above.
fn skipped_status(context: String, why: &str) -> CiStatus {
    CiStatus {
        context,
        job: None,
        state: "skipped".to_owned(),
        description: Some(why.to_owned()),
        after_failure: why == AFTER_FAILURE,
    }
}

/// What expressions of a run can read. No job has finished yet.
fn state_of(run: &Run) -> Result<RunState> {
    let contexts = run.contexts.clone();
    Ok(RunState {
        contexts: contexts_of(
            contexts,
            &run.workflow_name,
            run.id,
            (run.number, run.attempt),
        )?,
        is_cancelled: run.cancel_requested_at.is_some(),
        ..RunState::default()
    })
}

/// The contexts of a run as they're stored, with what its number and name
/// add.
pub(crate) fn contexts_of(
    stored: serde_json::Value,
    workflow_name: &str,
    run: RunId,
    (number, attempt): (i32, i32),
) -> Result<BTreeMap<String, Value>> {
    let mut contexts: BTreeMap<String, Value> =
        serde_json::from_value(stored).map_err(ServiceError::internal)?;
    if let Some(Value::Object(github)) = contexts.get("github") {
        let mut github = Object::clone(github);
        github::of_run(
            &mut github,
            workflow_name,
            &run.to_string(),
            (number, attempt),
        );
        contexts.insert("github".to_owned(), github.into());
    }
    Ok(with_slath(contexts))
}

/// Contexts as they're stored, with all that expressions find in `slath`.
fn with_slath(mut contexts: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    let (nothing, github) = (Object::default(), contexts.get("github"));
    if let Some(Value::Object(github)) = github {
        let own = match contexts.get("slath") {
            Some(Value::Object(own)) => own,
            _ => &nothing,
        };
        let slath = slath(github, own);
        contexts.insert("slath".to_owned(), slath.into());
    }
    contexts
}

fn object(json: serde_json::Value) -> Result<Object> {
    match serde_json::from_value(json).map_err(ServiceError::internal)? {
        Value::Object(object) => Ok(Object::clone(&object)),
        _ => Ok(Object::default()),
    }
}

/// Ends a run and has the one that waits for its group continue. A run that
/// ends right as it starts has kept nobody waiting.
pub(crate) async fn end(
    tx: &mut sqlx::PgConnection,
    run: &Run,
    state: &str,
    error: Option<&str>,
) -> Result<()> {
    db::finish(tx, run.id, state, error).await?;
    if let Some(group) = &run.concurrency_group
        && let Some(next) = db::waiting_in_group(&mut *tx, (run.repo_id, &run.trust), group).await?
    {
        continue_later(tx, next).await?;
    }
    tell_with_change(tx, run.without_change_of).await
}

/// Has the run with the change say what the one without it has shown.
pub(crate) async fn tell_with_change(
    tx: &mut sqlx::PgConnection,
    run: Option<RunId>,
) -> Result<()> {
    match run {
        Some(run) => continue_later(tx, run).await,
        None => Ok(()),
    }
}

pub(crate) async fn continue_later(tx: &mut sqlx::PgConnection, run: RunId) -> Result<()> {
    let payload = serde_json::json!({ "run_id": run.to_string() });
    let job = slath_db::jobs::NewJob::new("default", WORKFLOW_CONTINUE, payload);
    slath_db::jobs::enqueue(tx, &job).await?;
    Ok(())
}

/// What all runs that one event starts have in common.
pub(crate) struct Trigger<'a> {
    pub repo: &'a Repo,
    /// The same one starts each workflow only once.
    pub key: String,
    /// As on GitHub: `push`, `pull_request`, …
    pub event: &'static str,
    pub commit: &'a ObjectId,
    pub ref_name: &'a [u8],
    pub at: OffsetDateTime,
    pub actor: Option<UserId>,
    /// The merge request and its revision.
    pub mr: Option<(Uuid, i32)>,
    pub standing: Standing,
    /// Whether the settings approve it, should it be external.
    pub is_by_known_author: bool,
    pub github: Object,
    /// Given by whoever started it by hand, typed.
    pub inputs: Object,
    /// The test files that the merge request adds or changes, if a workflow
    /// asks for them.
    pub changed_tests: Option<ChangedTests>,
    /// What the change touches, if a workflow asks for it.
    pub affected: Option<Affected>,
}

impl Trigger<'_> {
    /// It gets no secrets.
    pub(crate) const fn is_external(&self) -> bool {
        self.standing.is_external()
    }
}

/// Whether a workflow may depend on which files changed. Finding out costs
/// time, so it's only done for those.
pub(crate) fn asks_for_paths(files: &[File]) -> bool {
    let words = ["paths", "affected"];
    let asks = |text: &String| words.iter().any(|word| text.contains(word));
    let asks = |file: &File| file.text.as_ref().is_ok_and(asks);
    files.iter().any(asks)
}

/// Branches and tags do, but not the branches that show the merge requests
/// of forks: a maintainer who pushes there would run foreign code as their
/// own, with the repository's secrets.
pub(crate) fn starts_workflows(name: &[u8]) -> bool {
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
            ..
        } => {
            let jobs = jobs.into_iter().map(|job| {
                let planned = job.planned;
                let (container, services) = (&job.payload.container, &job.payload.services);
                let needs_containers = container.is_some() || !services.is_empty();
                Ok(NewJob {
                    id: Uuid::now_v7(),
                    position: position(job.position),
                    name: planned.name,
                    context: job.context,
                    labels: planned.labels,
                    payload: serde_json::to_value(&job.payload)?,
                    step_names: job.step_names,
                    matrix: Some(serde_json::to_value(&planned.matrix)?),
                    strategy: serde_json::to_value(&planned.strategy)?,
                    continue_on_error: planned.continue_on_error,
                    timeout_minutes: count(planned.timeout_minutes.unwrap_or(TIMEOUT_MINUTES)),
                    cancel_in_progress: planned
                        .concurrency
                        .as_ref()
                        .is_some_and(|group| group.cancel_in_progress),
                    concurrency_group: planned.concurrency.map(|group| group.name),
                    token_scopes: crate::ci_tasks::token_scopes(job.permissions),
                    wants_identity: job.permissions.id_token,
                    needs_containers,
                })
            });
            let jobs: serde_json::Result<Vec<NewJob>> = jobs.collect();
            let jobs = jobs.map_err(ServiceError::internal)?;
            let limits = (fail_fast, max_parallel.map(count));
            db::queue(tx, run, key, limits, &jobs).await?;
        }
        Next::Skip { .. } => {
            let outcome = Outcome::Skipped.name();
            db::finish_file_job(tx, run, key, outcome, &none, None).await?;
        }
        Next::Cancel => {
            let outcome = Outcome::Cancelled.name();
            db::finish_file_job(tx, run, key, outcome, &none, None).await?;
        }
        Next::Fail { context, why } => {
            let outcome = Outcome::Failure.name();
            db::finish_file_job(tx, run, key, outcome, &none, Some((&context, &why))).await?;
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

/// A job that passed in an earlier attempt.
fn passed_before(job: RunnerJob) -> Passed {
    Passed {
        position: usize::try_from(job.position).unwrap_or_default(),
        name: job.name,
        context: job.context,
        matrix: job.matrix.unwrap_or_default(),
    }
}

fn position(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

fn positions(all: &[usize]) -> Vec<i32> {
    all.iter().map(|&n| position(n)).collect()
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
