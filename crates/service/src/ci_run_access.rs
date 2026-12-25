// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading and cancelling CI runs.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_db::ci_runs::{self as db, JobInfo, RunFilter, RunInfo, TaskInfo};
use slath_git::ObjectId;

use crate::Services;
use crate::ci_runs::{continue_later, end};
use crate::error::{Result, ServiceError};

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
    pub run: RunInfo,
    pub jobs: Vec<(JobInfo, Vec<TaskInfo>)>,
}

/// Which runs to list, as given by the caller.
#[derive(Debug, Clone, Default)]
pub struct RunQuery {
    pub commit: Option<String>,
    /// A branch or tag, with or without `refs/heads/`.
    pub ref_name: Option<String>,
    pub state: Option<String>,
}

impl Services {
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
        let ref_name = query.ref_name.as_ref().map(|name| {
            if name.starts_with("refs/") {
                name.clone()
            } else {
                format!("refs/heads/{name}")
            }
        });
        let filter = RunFilter {
            number: None,
            commit_oid: commit.as_ref().map(ObjectId::as_str),
            ref_name: ref_name.as_ref().map(String::as_bytes),
            state: query.state.as_deref(),
        };
        let page = (
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1),
        );
        let mut runs = db::list(&self.pool, a.repo.id, filter, page).await?;
        let has_more = runs.len() > limit;
        runs.truncate(limit);
        let mut hidden: HashMap<String, bool> = HashMap::new();
        let mut shown = Vec::with_capacity(runs.len());
        for run in runs {
            let is_hidden = match hidden.get(&run.commit_oid) {
                Some(is_hidden) => *is_hidden,
                None => {
                    let is_hidden = self.hides_run(subject, a.repo.id, &run).await?;
                    hidden.insert(run.commit_oid.clone(), is_hidden);
                    is_hidden
                }
            };
            if !is_hidden {
                shown.push(run);
            }
        }
        Ok((shown, has_more))
    }

    pub async fn ci_run(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<RunDetails> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let run = self.visible_run(subject, a.repo.id, number).await?;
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
        let run = self.visible_run(subject, a.repo.id, number).await?;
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
        let run = self.visible_run(subject, a.repo.id, number).await?;
        self.run_details(run).await
    }

    async fn visible_run(&self, subject: &Subject, repo: RepoId, number: i32) -> Result<RunInfo> {
        let filter = RunFilter {
            number: Some(number),
            ..RunFilter::default()
        };
        let run = db::list(&self.pool, repo, filter, (0, 1)).await?.pop();
        let run = run.ok_or(ServiceError::NotFound)?;
        if self.hides_run(subject, repo, &run).await? {
            return Err(ServiceError::NotFound);
        }
        Ok(run)
    }

    /// A run shows names and errors from the files of its commit, so it's
    /// hidden from agents that must not see the commit.
    async fn hides_run(&self, subject: &Subject, repo: RepoId, run: &RunInfo) -> Result<bool> {
        let commit = ObjectId::parse(&run.commit_oid).map_err(ServiceError::internal)?;
        self.content_trust_hides_commit(subject, repo, &commit)
            .await
    }

    async fn run_details(&self, run: RunInfo) -> Result<RunDetails> {
        let mut tasks: HashMap<String, Vec<TaskInfo>> = HashMap::new();
        for task in db::task_infos(&self.pool, run.id).await? {
            tasks.entry(task.key.clone()).or_default().push(task);
        }
        let jobs = db::job_infos(&self.pool, run.id).await?;
        let jobs = jobs.into_iter().map(|job| {
            let tasks = tasks.remove(&job.key).unwrap_or_default();
            (job, tasks)
        });
        Ok(RunDetails {
            jobs: jobs.collect(),
            run,
        })
    }
}
