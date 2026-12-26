// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Why jobs of Slath's own CI failed on a commit, without the way from a
//! check to its run, its job, its step, and its log.

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_db::ci_failures::{self as db, FailedTask};
use slath_db::statuses::{Status, StatusRun};
use slath_runner_protocol::report::{Outcome, StepState};

use crate::Services;
use crate::ci_logs::LogEnd;
use crate::error::Result;

/// How many an answer has that is about more than failures.
pub const IN_AN_ANSWER: usize = 10;

/// A failed job, or a run that couldn't start one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The name of its status.
    pub context: String,
    /// `failure` or `error`.
    pub state: String,
    pub run: StatusRun,
    /// Why it ended as it did, if no step says it.
    pub message: Option<String>,
    /// The first step that failed.
    pub step: Option<FailedStep>,
    /// The end of what this step has printed, or the job without one.
    pub log: LogEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedStep {
    /// From 0.
    pub index: u32,
    pub name: String,
    /// Of its program, if that's why it failed.
    pub exit_code: Option<i32>,
}

impl Services {
    /// Those behind the statuses of a commit, for whoever may read these,
    /// and whether there are more.
    pub async fn ci_failures(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        commit: &str,
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<Failure>, bool)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let statuses = self.commit_statuses(subject, (ns, repo), commit).await?;
        let found = self.failures(a.repo.id, &statuses, (offset, limit));
        let (found, total) = found.await?;
        let has_more = offset.saturating_add(found.len()) < total;
        Ok((found, has_more))
    }

    /// Those behind statuses that the subject may read, and how many there
    /// are in all.
    pub(crate) async fn failures(
        &self,
        repo: RepoId,
        statuses: &[Status],
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<Failure>, usize)> {
        let failed = |s: &&Status| s.is_ci && matches!(s.state.as_str(), "failure" | "error");
        let all = statuses.iter().filter(failed);
        let all: Vec<_> = all.filter_map(|s| Some((s, s.run.as_ref()?))).collect();
        let some = || all.iter().skip(offset).take(limit);
        let runs: Vec<i32> = some().map(|(_, run)| run.number).collect();
        if runs.is_empty() {
            return Ok((Vec::new(), all.len()));
        }
        let contexts: Vec<String> = some().map(|(status, _)| status.context.clone()).collect();
        let tasks = db::tasks(&self.pool, repo, (&runs, &contexts)).await?;
        let mut found = Vec::with_capacity(runs.len());
        for (status, run) in some() {
            let is_its = |t: &&FailedTask| t.number == run.number && t.context == status.context;
            let (message, step, log) = match tasks.iter().find(is_its) {
                Some(task) => {
                    let step = failed_step(task);
                    let index = step.as_ref().map(|step| step.index);
                    let log = self.end_of_log(task, index).await?;
                    (task.message.clone(), step, log)
                }
                // The workflow or the job couldn't start.
                None => (status.description.clone(), None, LogEnd::default()),
            };
            found.push(Failure {
                context: status.context.clone(),
                state: status.state.clone(),
                run: (*run).clone(),
                message,
                step,
                log,
            });
        }
        Ok((found, all.len()))
    }
}

/// The first step that made the job fail.
fn failed_step(task: &FailedTask) -> Option<FailedStep> {
    let steps: Vec<StepState> = serde_json::from_value(task.steps.clone()).unwrap_or_default();
    let found = (0..).zip(steps).find_map(|(index, state)| match state {
        StepState::Finished {
            outcome: Outcome::Failure,
            exit_code,
            ..
        } => Some((index, exit_code)),
        _ => None,
    });
    let (index, exit_code) = found?;
    let name = task.step_names.get(usize::try_from(index).ok()?);
    Some(FailedStep {
        index,
        name: name.cloned().unwrap_or_default(),
        exit_code,
    })
}
