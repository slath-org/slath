// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading and cancelling CI runs.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_db::ci_artifacts::Artifact;
use slath_db::ci_attempts::AttemptInfo;
use slath_db::ci_runs::{self as db, JobInfo, RunFilter, RunInfo, TaskInfo};
use slath_git::ObjectId;
use slath_runner_protocol::report::{Outcome, StepState};
use time::{Duration, OffsetDateTime};

use crate::Services;
use crate::ci_dispatch::full_name;
use crate::ci_runs::{continue_later, end};
use crate::ci_times::Times;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// The states of a run, as filters take them.
pub const RUN_STATES: [&str; 7] = [
    "awaiting_approval",
    "waiting",
    "running",
    "success",
    "failure",
    "cancelled",
    "error",
];

/// A run with the jobs of its file, and what each has become.
#[derive(Debug, Clone)]
pub struct RunDetails {
    /// If it's about an earlier attempt, as that one ended.
    pub run: RunInfo,
    /// All of them, the first one first.
    pub attempts: Vec<AttemptInfo>,
    /// What it was given, as text, if someone started it by hand.
    pub inputs: Option<BTreeMap<String, String>>,
    pub jobs: Vec<(JobInfo, Vec<TaskInfo>)>,
    pub artifacts: Vec<Artifact>,
    /// How long its jobs usually take; empty once it's over.
    pub times: Arc<Times>,
}

/// A run by its number, and which of its attempts: the newest one if it
/// isn't given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunAt {
    pub number: i32,
    pub attempt: Option<i32>,
}

impl From<i32> for RunAt {
    fn from(number: i32) -> Self {
        Self {
            number,
            attempt: None,
        }
    }
}

/// What a job for a runner is called in addresses, such as `test.2`.
pub fn task_id(task: &TaskInfo) -> String {
    db::job_id((&task.key, task.position), task.has_matrix)
}

/// The key and position behind a [`task_id`].
pub(crate) fn place_of(id: &str) -> Option<(&str, i32)> {
    match id.split_once('.') {
        None => Some((id, 0)),
        Some((key, number)) => {
            let number: i32 = number.parse().ok()?;
            (number > 0).then(|| (key, number - 1))
        }
    }
}

/// A step of a job, as its runner has reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepInfo {
    pub name: String,
    pub state: &'static str,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
}

/// The steps of a job in their order. The runner measures from the start of
/// the job, so its clock doesn't matter.
pub fn steps_of(task: &TaskInfo) -> Vec<StepInfo> {
    let reported: Vec<StepState> = serde_json::from_value(task.steps.clone()).unwrap_or_default();
    let after = |ms: u64| {
        let time = Duration::milliseconds(i64::try_from(ms).unwrap_or(i64::MAX));
        task.started_at.and_then(|start| start.checked_add(time))
    };
    let step = |(place, name): (usize, &String)| {
        let known = reported.get(place).copied().unwrap_or_default();
        let (state, started_at, finished_at) = match known {
            // Its runner didn't come so far, or has gone silent.
            StepState::Waiting if task.finished_at.is_some() => ("skipped", None, None),
            StepState::Waiting => ("waiting", None, None),
            StepState::Running { started_ms } => match task.finished_at {
                None => ("running", after(started_ms), None),
                end => ("cancelled", after(started_ms), end),
            },
            StepState::Finished {
                started_ms,
                took_ms,
                outcome,
            } => {
                let state = match outcome {
                    Outcome::Success => "success",
                    Outcome::Failure => "failure",
                    Outcome::IgnoredFailure => "ignored_failure",
                    Outcome::Cancelled => "cancelled",
                    Outcome::Skipped => "skipped",
                };
                let end = after(started_ms.saturating_add(took_ms));
                (state, after(started_ms), end)
            }
        };
        StepInfo {
            name: name.clone(),
            state,
            started_at,
            finished_at,
        }
    };
    task.step_names.iter().enumerate().map(step).collect()
}

/// Which runs to list, as given by the caller.
#[derive(Debug, Clone, Default)]
pub struct RunQuery {
    pub commit: Option<String>,
    /// A branch or tag, with or without `refs/heads/`.
    pub ref_name: Option<String>,
    pub state: Option<String>,
    pub is_over: Option<bool>,
}

impl Services {
    /// Whether to offer the list of runs: a repository without CI has none.
    pub async fn has_ci_runs(&self, a: &RepoAccess) -> bool {
        if !self.config.ci.enabled {
            return false;
        }
        let had_any = db::had_any(&self.pool, a.repo.id).await;
        had_any.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "looking up whether a repository has CI runs failed");
            false
        })
    }

    /// A repository's runs, newest first, and whether there are more. A
    /// page can be shorter if some are hidden from the caller.
    pub async fn ci_runs(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        query: &RunQuery,
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<RunInfo>, bool)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        if let Some(state) = &query.state
            && !RUN_STATES.contains(&state.as_str())
        {
            let message = format!("Use one of: {}.", RUN_STATES.join(", "));
            return Err(ServiceError::invalid("state", "invalid", message));
        }
        let commit = query.commit.as_deref().map(ObjectId::parse).transpose();
        let commit = commit.map_err(|_| {
            ServiceError::invalid("commit", "invalid", "Give the full ID of a commit.")
        })?;
        let ref_name = query.ref_name.as_deref();
        let ref_name = ref_name.map(|name| full_name(Some(name), &a.repo.default_branch));
        let filter = RunFilter {
            number: None,
            commit_oid: commit.as_ref().map(ObjectId::as_str),
            ref_name: ref_name.as_ref().map(String::as_bytes),
            state: query.state.as_deref(),
            is_over: query.is_over,
        };
        let page = (
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1),
        );
        let mut runs = db::list(&self.pool, a.repo.id, filter, page).await?;
        let has_more = runs.len() > limit;
        runs.truncate(limit);
        Ok((self.shown_runs(subject, runs).await?, has_more))
    }

    pub async fn ci_run(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        run: RunAt,
    ) -> Result<RunDetails> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let run = self.visible_run(subject, a.repo.id, run).await?;
        self.run_details(run).await
    }

    /// Stops a run: what no runner has yet is cancelled at once, the rest
    /// when its runners hear of it. One that has ended stays as it is, so
    /// it does no harm if two people cancel it.
    pub async fn cancel_ci_run(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<RunDetails> {
        let a = self
            .repo_access(subject, ns, repo, Action::CiCancel)
            .await?;
        let Subject::User { id: by, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let run = self.visible_run(subject, a.repo.id, number.into()).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // Whoever changes a group takes it before its runs.
        if let Some(group) = &run.concurrency_group {
            db::lock_group(&mut tx, a.repo.id, group).await?;
        }
        let locked = db::lock(&mut tx, run.id).await?;
        let locked = locked.ok_or(ServiceError::NotFound)?;
        if db::request_cancel(&mut tx, run.id, Some(*by)).await? {
            if locked.state == "running" {
                continue_later(&mut tx, run.id).await?;
            } else {
                end(&mut tx, &locked, "cancelled", None).await?;
            }
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        let run = self.visible_run(subject, a.repo.id, number.into()).await?;
        self.run_details(run).await
    }

    /// The subjects of the commits that runs are for, by commit. A run can
    /// be shown without: a missing one is no error.
    pub async fn run_subjects(&self, a: &RepoAccess, runs: &[RunInfo]) -> HashMap<String, String> {
        let commits = runs.iter().map(|run| run.commit_oid.as_str());
        let (path, timeout) = (self.repo_path(a.repo.id), std::time::Duration::from_secs(2));
        match slath_git::browse::subjects(&self.runner, &path, commits, timeout).await {
            Ok(found) => {
                let subjects = found.into_iter();
                subjects.map(|(c, (_, subject))| (c, subject)).collect()
            }
            Err(e) => {
                tracing::warn!(error = %e, "reading the subjects of commits failed");
                HashMap::new()
            }
        }
    }

    pub(crate) async fn visible_run(
        &self,
        subject: &Subject,
        repo: RepoId,
        at: RunAt,
    ) -> Result<RunInfo> {
        let filter = RunFilter {
            number: Some(at.number),
            ..RunFilter::default()
        };
        let run = db::list(&self.pool, repo, filter, (0, 1)).await?.pop();
        let mut run = run.ok_or(ServiceError::NotFound)?;
        if self.hides_run(subject, &run).await? {
            return Err(ServiceError::NotFound);
        }
        if let Some(attempt) = at.attempt.filter(|attempt| *attempt != run.attempt) {
            let all = slath_db::ci_attempts::list(&self.pool, run.id).await?;
            let then = all.into_iter().find(|then| then.attempt == attempt);
            let then = then.ok_or(ServiceError::NotFound)?;
            run.attempt = attempt;
            run.trust = then.trust;
            run.state = then.state;
            run.started_at = then.started_at;
            run.finished_at = then.finished_at;
            // These are about the newest one.
            run.error = None;
            run.concurrency_group = None;
            run.cancel_requested_at = None;
            run.cancel_requested_by = None;
        }
        Ok(run)
    }

    /// Without those that [`Self::hides_run`].
    pub(crate) async fn shown_runs(
        &self,
        subject: &Subject,
        runs: Vec<RunInfo>,
    ) -> Result<Vec<RunInfo>> {
        let mut hidden: HashMap<(RepoId, String), bool> = HashMap::new();
        let mut shown = Vec::with_capacity(runs.len());
        for run in runs {
            let commit = (run.repo_id, run.commit_oid.clone());
            let is_hidden = match hidden.get(&commit) {
                Some(is_hidden) => *is_hidden,
                None => {
                    let is_hidden = self.hides_run(subject, &run).await?;
                    hidden.insert(commit, is_hidden);
                    is_hidden
                }
            };
            if !is_hidden {
                shown.push(run);
            }
        }
        Ok(shown)
    }

    /// A run shows names and errors from the files of its commit, so it's
    /// hidden from agents that must not see the commit.
    async fn hides_run(&self, subject: &Subject, run: &RunInfo) -> Result<bool> {
        let commit = ObjectId::parse(&run.commit_oid).map_err(ServiceError::internal)?;
        self.content_trust_hides_commit(subject, run.repo_id, &commit)
            .await
    }

    async fn run_details(&self, run: RunInfo) -> Result<RunDetails> {
        let mut tasks: HashMap<String, Vec<TaskInfo>> = HashMap::new();
        for task in db::task_infos(&self.pool, run.id, run.attempt).await? {
            tasks.entry(task.key.clone()).or_default().push(task);
        }
        let jobs = db::job_infos(&self.pool, run.id, run.attempt).await?;
        let jobs = jobs.into_iter().map(|job| {
            let tasks = tasks.remove(&job.key).unwrap_or_default();
            (job, tasks)
        });
        let inputs = match run.event.as_str() {
            "workflow_dispatch" => Some(db::inputs(&self.pool, run.id).await?),
            _ => None,
        };
        Ok(RunDetails {
            jobs: jobs.collect(),
            attempts: slath_db::ci_attempts::list(&self.pool, run.id).await?,
            artifacts: self.artifacts_of((run.id, run.attempt)).await?,
            times: self.usual_times(&run).await?,
            inputs,
            run,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn a_job_is_found_under_its_name() {
        assert_eq!(place_of("build"), Some(("build", 0)));
        assert_eq!(place_of("test.2"), Some(("test", 1)));
        for bad in [
            "test.0",
            "test.-1",
            "test.",
            "test.x",
            "test.1.2",
            "test.9999999999",
        ] {
            assert_eq!(place_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn steps_have_the_times_of_the_server() {
        let mut task = TaskInfo {
            key: "a".to_owned(),
            position: 1,
            has_matrix: true,
            matrix: None,
            name: "a".to_owned(),
            context: "CI / a".to_owned(),
            labels: Vec::new(),
            state: "running".to_owned(),
            message: None,
            step_names: ["one", "two", "three"].map(str::to_owned).to_vec(),
            steps: json!([
                {"finished": {"started_ms": 500, "took_ms": 1500, "outcome": "ignored_failure"}},
                {"running": {"started_ms": 2000}},
                "waiting",
            ]),
            log_size: 0,
            run_attempt: 1,
            queued_at: datetime!(2026-12-26 10:00 UTC),
            started_at: Some(datetime!(2026-12-26 10:01 UTC)),
            finished_at: None,
        };
        let seen = |task: &TaskInfo| -> Vec<_> {
            let seconds = |at: Option<OffsetDateTime>| at.map(|at| at.second());
            let steps = steps_of(task).into_iter();
            let shown = steps.map(|s| (s.state, seconds(s.started_at), seconds(s.finished_at)));
            shown.collect()
        };
        let first = ("ignored_failure", Some(0), Some(2));
        let now = [first, ("running", Some(2), None), ("waiting", None, None)];
        assert_eq!(seen(&task), now);
        assert_eq!(task_id(&task), "a.2");
        // Its runner has gone silent.
        task.finished_at = Some(datetime!(2026-12-26 10:01:30 UTC));
        let end = [
            first,
            ("cancelled", Some(2), Some(30)),
            ("skipped", None, None),
        ];
        assert_eq!(seen(&task), end);
        // No runner had it, or the first report hasn't come.
        task.steps = json!([]);
        task.finished_at = None;
        assert!(steps_of(&task).iter().all(|step| step.state == "waiting"));
    }
}
