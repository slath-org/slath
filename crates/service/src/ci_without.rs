// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The tests of a merge request without its change: a job that says so runs
//! again on the code before it, with only the tests, and has to fail there.

use std::collections::HashMap;

use slath_ci::here::keep;
use slath_ci::start::File;
use slath_ci::without::{Seen, Verdict, Without, context, verdict};
use slath_core::authz::RepoState;
use slath_core::ids::{MergeRequestId, RunId};
use slath_db::ci_runs::{self, NewFileJob, Open, Run, RunnerJob, job_id};
use slath_db::ci_without::{self as db, NewWithout, WithoutJob};
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::merge_requests::Revision;
use slath_db::repos::Repo;
use slath_db::statuses::CiStatus;
use slath_db::worker::JobError;
use slath_git::browse::{ChangedFile, changed_files};
use slath_git::merge::{new_commit, write_commit};
use slath_git::overlay::with_files;
use slath_git::refs::{ci_run_pin, update_cas};
use slath_git::{GitError, ObjectId};
use slath_workflow::Workflow;

use crate::Services;
use crate::ci_runs::WORKFLOW_TRIGGER;
use crate::error::{Result, ServiceError};

/// The test files that a merge request adds or changes.
#[derive(Debug, Clone)]
pub(crate) struct ChangedTests {
    pub count: i32,
    /// What workflows read as `slath.changed_tests`: none if there are more
    /// than anyone would put into a command.
    pub names: Vec<String>,
}

/// Whether a workflow may ask for the changed tests. Finding them costs
/// time, so it's only done for those.
pub(crate) fn asks_for_tests(files: &[File]) -> bool {
    let words = ["fails-without-change", "changed_tests"];
    let asks = |text: &String| words.iter().any(|word| text.contains(word));
    files.iter().any(|file| file.text.as_ref().is_ok_and(asks))
}

impl Services {
    /// The test files that a revision adds or changes, as its head has
    /// them. None if nobody can tell what it changes.
    pub(crate) async fn changed_tests(
        &self,
        repo: &Repo,
        revision: &Revision,
    ) -> Result<Option<Vec<ChangedFile>>> {
        let Some(base) = &revision.merge_base_oid else {
            return Ok(None);
        };
        let base = ObjectId::parse(base).map_err(ServiceError::internal)?;
        let head = ObjectId::parse(&revision.head_oid).map_err(ServiceError::internal)?;
        let dir = self.repo_path(repo.id);
        let files = changed_files(&self.runner, &dir, Some(&base), &head).await;
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let mut files = files.map_err(ServiceError::internal)?;
        files.retain(|file| !file.is_deleted() && classes.is_test(&file.path));
        for file in &mut files {
            // Code that became a test stays where the rest expects it.
            file.renamed_from.take_if(|from| !classes.is_test(from));
        }
        Ok(Some(files))
    }

    pub(crate) fn names_of_tests(&self, files: &[ChangedFile]) -> ChangedTests {
        let has_room = files.len() <= self.config.limits.ci_changed_tests;
        let name = |file: &ChangedFile| String::from_utf8_lossy(&file.path).into_owned();
        ChangedTests {
            count: i32::try_from(files.len()).unwrap_or(i32::MAX),
            names: files.iter().filter(|_| has_room).map(name).collect(),
        }
    }

    /// Takes over what a run without the change has shown since the one with
    /// it ended.
    pub(crate) async fn follow_without_change(&self, id: RunId) -> Result<()> {
        let Some(asking) = db::asking(&self.pool, id).await? else {
            return Ok(());
        };
        let Ok(workflow) = self.workflow_of(&asking).await? else {
            return Ok(());
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(run) = ci_runs::lock(&mut tx, id).await? else {
            return Ok(());
        };
        let reported = look_without_change(&mut tx, &run, &workflow).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let commit = (Some(run.number), run.commit_oid.as_str());
        self.announce(run.repo_id, commit, &reported).await
    }

    /// The `workflow.trigger` job that starts a run without the change.
    pub(crate) async fn run_without_trigger(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let of = job.payload.get("without_change_of");
        let of = of.and_then(serde_json::Value::as_str);
        let Some(of) = of.and_then(|id| id.parse().ok()) else {
            return Err(JobError::Permanent("the payload isn’t valid".to_owned()));
        };
        self.start_without_change(of)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))
    }

    async fn start_without_change(&self, of: RunId) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let run = ci_runs::lock(&mut tx, of).await?;
        // Making the commit takes a while and more connections.
        tx.commit().await.map_err(ServiceError::internal)?;
        let Some((run, (mr, seq))) = run.and_then(|run| run.mr.map(|mr| (run, mr))) else {
            return Ok(());
        };
        let mr = MergeRequestId::from_uuid(mr);
        let m = slath_db::merge_requests::get_by_id(&self.pool, mr).await?;
        let repo = slath_db::repos::get(&self.pool, run.repo_id).await?;
        let (Some(m), Some(repo)) = (m, repo) else {
            return Ok(());
        };
        // Nobody waits for the answer anymore.
        if m.revisions != seq || m.state != "open" || repo.state != RepoState::Active {
            return Ok(());
        }
        let revisions = slath_db::merge_requests::revisions(&self.pool, m.id).await?;
        let Some(revision) = revisions.iter().find(|r| r.seq == seq) else {
            return Ok(());
        };
        let open = Open {
            repo_id: run.repo_id,
            workflow_blob_oid: run.workflow_blob_oid.clone(),
            concurrency_group: None,
            commit_oid: run.commit_oid.clone(),
            mr: Some(mr),
            is_external: run.trust == "external",
            is_without_change: true,
        };
        let Ok(workflow) = self.workflow_of(&open).await? else {
            return Ok(());
        };
        let Some((commit, error)) = self
            .commit_without_change(&repo, m.number, revision)
            .await?
        else {
            return Ok(());
        };

        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(run) = ci_runs::lock(&mut tx, of).await? else {
            return Ok(());
        };
        let ready = Jobs::read(&mut tx, &run, &workflow).await?.ready();
        if ready.is_empty() {
            return Ok(());
        }
        let mut only = workflow.clone();
        keep(&mut only, &ready);
        let jobs = only.jobs.iter().map(|job| NewFileJob {
            key: &job.id,
            needs: &job.needs,
        });
        let jobs: Vec<NewFileJob<'_>> = jobs.collect();
        let new = NewWithout {
            trigger_key: &format!("without:{of}:{}", run.attempt),
            commit_oid: commit.as_str(),
            contexts: &contexts_without_change(&run, &commit),
            error,
        };
        let Some(id) = db::insert(&mut tx, of, &new, &jobs).await? else {
            return Ok(());
        };
        if let (None, Some(new)) = (error, ci_runs::lock(&mut tx, id).await?) {
            self.enter(&mut tx, &new, &only).await?;
        }
        let reported = look_without_change(&mut tx, &run, &workflow).await?;
        // As for any run: its commit is there before others see it.
        let dir = self.repo_path(repo.id);
        update_cas(&self.runner, &dir, &ci_run_pin(id), Some(&commit), None)
            .await
            .map_err(ServiceError::internal)?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.ci_news.spread();
        let head = (Some(run.number), run.commit_oid.as_str());
        self.announce(repo.id, head, &reported).await
    }

    /// The code before a revision's change, with only its tests. If Git
    /// refuses to make it, the commit is the one before the change, with the
    /// reason why nothing runs. None if nobody can tell what has changed.
    async fn commit_without_change(
        &self,
        repo: &Repo,
        number: i32,
        revision: &Revision,
    ) -> Result<Option<(ObjectId, Option<&'static str>)>> {
        let files = self.changed_tests(repo, revision).await?;
        let (Some(files), Some(base)) = (files, &revision.merge_base_oid) else {
            return Ok(None);
        };
        let base = ObjectId::parse(base).map_err(ServiceError::internal)?;
        let dir = self.repo_path(repo.id);
        let index = self.config.storage.data_dir.join("tmp");
        std::fs::create_dir_all(&index).map_err(ServiceError::internal)?;
        let index = index.join(format!("index-{}", uuid::Uuid::now_v7()));
        let tree = match with_files(&self.runner, &dir, &base, &files, &index).await {
            Ok(tree) => tree,
            Err(GitError::Failed { stderr, .. }) => {
                let stderr = String::from_utf8_lossy(&stderr);
                tracing::warn!(repo = %repo.id, number, %stderr, "no commit without the change");
                let why = "Git can’t put the tests on the code before the change";
                return Ok(Some((base, Some(why))));
            }
            Err(e) => return Err(ServiceError::internal(e)),
        };
        // The same each time it's tried.
        let at = revision.created_at.unix_timestamp();
        let who = format!("Slath <{}> {at} +0000", self.noreply_address("slath"));
        let message = format!("Merge request {number} without its change: the tests should fail");
        let commit = new_commit(&tree, &[base], &who, &who, None, &message);
        let commit = write_commit(&self.runner, &dir, &commit).await;
        Ok(Some((commit.map_err(ServiceError::internal)?, None)))
    }
}

/// What expressions read without the change: the same event, but the commit
/// is the one that the jobs get.
fn contexts_without_change(run: &Run, commit: &ObjectId) -> serde_json::Value {
    let mut contexts = run.contexts.clone();
    if let Some(sha) = contexts.pointer_mut("/github/sha") {
        *sha = commit.as_str().into();
    }
    let is_without = serde_json::json!(true);
    if let Some(own) = contexts.pointer_mut("/slath/without_change") {
        *own = is_without;
    }
    contexts
}

/// Whether a job of the file has to fail without the change.
pub(crate) fn has_to_fail(workflow: &Workflow, key: &str) -> bool {
    let mut jobs = workflow.jobs.iter();
    jobs.any(|job| job.id == key && job.fails_without_change.is_some())
}

/// Reports what's known now about the jobs of `run` that have to fail
/// without the change, and has them run without it as soon as the last of
/// them has ended with it. The caller holds the run.
pub(crate) async fn look_without_change(
    tx: &mut sqlx::PgConnection,
    run: &Run,
    workflow: &Workflow,
) -> Result<Vec<CiStatus>> {
    if run.changed_tests.is_none() {
        return Ok(Vec::new());
    }
    let jobs = Jobs::read(tx, run, workflow).await?;
    if !jobs.ready().is_empty() && run.cancel_requested_at.is_none() {
        let payload = serde_json::json!({ "without_change_of": run.id.to_string() });
        let key = format!("{WORKFLOW_TRIGGER}:without:{}:{}", run.id, run.attempt);
        let job = NewJob::new("default", WORKFLOW_TRIGGER, payload).dedupe_key(key);
        slath_db::jobs::enqueue(&mut *tx, &job).await?;
    }
    Ok(db::report(&mut *tx, run.id, jobs.checks()).await?)
}

/// The jobs of a run that have to fail without the change.
struct Jobs {
    number: i32,
    has_tests: bool,
    /// The IDs of those in the file, and whether each has ended.
    in_file: Vec<(String, bool)>,
    /// What came of them with the change.
    with: Vec<RunnerJob>,
    /// All jobs of the runs without it, those of the newest last.
    without: Vec<WithoutJob>,
}

impl Jobs {
    async fn read(tx: &mut sqlx::PgConnection, run: &Run, workflow: &Workflow) -> Result<Self> {
        let mut in_file = ci_runs::file_jobs(&mut *tx, run.id).await?;
        in_file.retain(|job| has_to_fail(workflow, &job.key));
        let mut with = ci_runs::runner_jobs(&mut *tx, run.id).await?;
        with.retain(|job| in_file.iter().any(|of_file| of_file.key == job.key));
        let without = match in_file.is_empty() {
            true => Vec::new(),
            false => db::jobs(&mut *tx, run.id).await?,
        };
        let in_file = in_file.into_iter();
        Ok(Self {
            number: run.number,
            has_tests: run.changed_tests.is_some_and(|count| count > 0),
            in_file: in_file
                .map(|job| (job.key, job.outcome.is_some()))
                .collect(),
            with,
            without,
        })
    }

    /// The IDs of those to run without the change now: they've passed with
    /// it, and haven't run without it yet. None while another one goes on,
    /// so that they share a run.
    fn ready(&self) -> Vec<String> {
        if !self.has_tests || !self.in_file.iter().all(|(_, has_ended)| *has_ended) {
            return Vec::new();
        }
        let has_passed = |key: &str| {
            let mut jobs = self.with.iter().filter(|job| job.key == key).peekable();
            jobs.peek().is_some() && jobs.all(|job| job.state == "success")
        };
        let is_ready =
            |key: &&String| has_passed(key) && !self.without.iter().any(|job| job.key == **key);
        let keys = self.in_file.iter().map(|(key, _)| key);
        keys.filter(is_ready).cloned().collect()
    }

    /// A check for each of them that a runner has or had, with the number of
    /// the run to look at.
    fn checks(&self) -> Vec<(CiStatus, i32)> {
        // The newest wins.
        let mut without: HashMap<(&str, Option<i32>), &WithoutJob> = HashMap::new();
        for job in &self.without {
            let position = job.job.as_ref().map(|ran| ran.position);
            without.insert((&job.key, position), job);
        }
        let check = |job: &RunnerJob| {
            let place = |position| without.get(&(job.key.as_str(), position)).copied();
            let found = place(Some(job.position)).or_else(|| place(None));
            let mut runs = self.without.iter().filter(|other| other.key == job.key);
            // Without the change, its matrix may have become another one.
            let found = found.or_else(|| runs.next_back());
            let id = job_id((&job.key, job.position), job.matrix.is_some());
            let with = job
                .is_finished
                .then(|| Seen::with(&job.state, job.message.as_deref()));
            let Verdict { state, words } = verdict(self.has_tests, with.as_ref(), &far(job, found));
            let status = CiStatus {
                context: context(&job.context),
                job: Some(id),
                state: state.to_owned(),
                description: Some(words),
                after_failure: false,
            };
            (status, found.map_or(self.number, |job| job.run))
        };
        self.with.iter().map(check).collect()
    }
}

/// How far a job is without the change.
fn far(job: &RunnerJob, without: Option<&WithoutJob>) -> Without {
    let Some(without) = without else {
        return Without::NotYet;
    };
    let ran = without
        .job
        .as_ref()
        .filter(|ran| ran.position == job.position);
    match ran {
        Some(ran) if ran.is_finished => {
            let steps = serde_json::from_value(ran.steps.clone()).unwrap_or_default();
            let steps: Vec<slath_runner_protocol::report::StepState> = steps;
            Without::Ended(Seen::without(&ran.state, ran.message.as_deref(), &steps))
        }
        _ if without.run_is_over => {
            let why = without.run_error.as_deref();
            let why = why.unwrap_or("The job didn’t run without the change");
            Without::Ended(Seen::Nothing(why.to_owned()))
        }
        _ => Without::Runs,
    }
}
