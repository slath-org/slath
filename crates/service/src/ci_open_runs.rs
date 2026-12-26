// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What's running right now, in a repository or a whole organization. Pages
//! ask for it every few seconds, so it takes a few queries for all runs
//! together, and no process if the commits are known.

use std::collections::HashMap;
use std::sync::Mutex;

use slath_core::authz::{Action, Subject};
use slath_core::ids::{OrgId, RepoId, RunId};
use slath_db::ci_open_runs::{self as db, JobProgress};
use slath_db::ci_runs::RunInfo;
use time::OffsetDateTime;

use crate::Services;
use crate::ci_times::{Left, OpenJob, may_have_estimate};
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;
use crate::search::viewer;

/// A run that waits or runs.
#[derive(Debug, Clone)]
pub struct OpenRun {
    /// The name of its repository.
    pub repo: String,
    pub run: RunInfo,
    pub jobs: JobCounts,
    /// How long it may still take, if that's known.
    pub left: Option<Left>,
}

/// How many of a run's jobs are how far. Each combination of a matrix is
/// one, and what's skipped is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JobCounts {
    pub passed: i64,
    pub failed: i64,
    pub running: i64,
    pub waiting: i64,
}

impl JobCounts {
    fn add(&mut self, job: &JobProgress) {
        self.passed += job.passed;
        self.failed += job.failed;
        self.running += job.running;
        self.waiting += job.waiting;
        // It's not known yet which combinations it has.
        let is_planned = job.passed + job.failed + job.running + job.waiting > 0;
        if !is_planned && job.outcome.is_none() {
            self.waiting += 1;
        }
    }
}

/// The subjects of commits, which never change.
#[derive(Default)]
pub struct Subjects {
    known: Mutex<HashMap<(RepoId, String), String>>,
}

/// How many are told for a commit.
const ON_A_COMMIT: usize = 20;

/// Subjects kept per instance, each at most so long.
const SUBJECTS: usize = 10_000;
const SUBJECT_BYTES: usize = 500;

impl Services {
    /// A repository's runs that haven't ended, the longest first, and
    /// whether there are more.
    pub async fn open_ci_runs(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        limit: usize,
    ) -> Result<(Vec<OpenRun>, bool)> {
        self.authorize(subject, a, Action::RepoRead)?;
        let repos = HashMap::from([(a.repo.id, a.repo.name.clone())]);
        self.open_runs(subject, (repos, None), limit).await
    }

    /// Those on one commit, for someone who can read the repository.
    pub(crate) async fn open_ci_runs_on(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        commit: &str,
    ) -> Result<Vec<OpenRun>> {
        if !self.config.ci.enabled {
            return Ok(Vec::new());
        }
        let repos = HashMap::from([(a.repo.id, a.repo.name.clone())]);
        let runs = self.open_runs(subject, (repos, Some(commit)), ON_A_COMMIT);
        Ok(runs.await?.0)
    }

    /// Those of all repositories of an organization that the subject can
    /// read. The others aren't mentioned.
    pub async fn open_ci_runs_of_org(
        &self,
        subject: &Subject,
        org: OrgId,
        limit: usize,
    ) -> Result<(Vec<OpenRun>, bool)> {
        let org = slath_db::orgs::get(&self.pool, org).await?;
        let namespace = org.ok_or(ServiceError::NotFound)?.namespace_id;
        let repos = db::repos_with_any(&self.pool, namespace, &viewer(subject)).await?;
        self.open_runs(subject, (repos, None), limit).await
    }

    async fn open_runs(
        &self,
        subject: &Subject,
        (repos, commit): (HashMap<RepoId, String>, Option<&str>),
        limit: usize,
    ) -> Result<(Vec<OpenRun>, bool)> {
        let ids: Vec<RepoId> = repos.keys().copied().collect();
        let most = i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1);
        let mut runs = match ids.is_empty() {
            true => Vec::new(),
            false => db::list(&self.pool, &ids, commit, most).await?,
        };
        let has_more = runs.len() > limit;
        runs.truncate(limit);
        let runs = self.shown_runs(subject, runs).await?;
        let mut jobs: HashMap<RunId, Vec<JobProgress>> = HashMap::new();
        let ids: Vec<RunId> = runs.iter().map(|run| run.id).collect();
        if !ids.is_empty() {
            for job in db::jobs(&self.pool, &ids).await? {
                jobs.entry(job.run_id).or_default().push(job);
            }
        }
        let now = OffsetDateTime::now_utc();
        let mut open = Vec::with_capacity(runs.len());
        for run in runs {
            let jobs = jobs.remove(&run.id).unwrap_or_default();
            let mut counts = JobCounts::default();
            jobs.iter().for_each(|job| counts.add(job));
            let left = match may_have_estimate(&run) {
                true => {
                    let jobs = jobs.iter().map(|job| OpenJob {
                        key: &job.key,
                        needs: &job.needs,
                        is_over: job.outcome.is_some(),
                        started: job.started_at,
                    });
                    let jobs: Vec<_> = jobs.collect();
                    self.usual_times(&run).await?.left_of(&run, &jobs, now)
                }
                false => None,
            };
            open.push(OpenRun {
                repo: repos.get(&run.repo_id).cloned().unwrap_or_default(),
                run,
                jobs: counts,
                left,
            });
        }
        Ok((open, has_more))
    }

    /// The subjects of the commits that runs are for, by commit. A run can
    /// be shown without: a missing one is no error.
    pub async fn run_subjects(&self, runs: &[&RunInfo]) -> HashMap<String, String> {
        let mut found = HashMap::new();
        let mut unknown: HashMap<RepoId, Vec<&str>> = HashMap::new();
        if let Ok(known) = self.run_subjects.known.lock() {
            for run in runs {
                match known.get(&(run.repo_id, run.commit_oid.clone())) {
                    Some(subject) => {
                        found.insert(run.commit_oid.clone(), subject.clone());
                    }
                    None => unknown
                        .entry(run.repo_id)
                        .or_default()
                        .push(&run.commit_oid),
                }
            }
        }
        for (repo, commits) in unknown {
            let (path, timeout) = (self.repo_path(repo), std::time::Duration::from_secs(2));
            let commits = commits.into_iter();
            let read = slath_git::browse::subjects(&self.runner, &path, commits, timeout).await;
            let read = read.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "reading the subjects of commits failed");
                HashMap::new()
            });
            let mut known = self.run_subjects.known.lock().ok();
            for (commit, (_, subject)) in read {
                if let Some(known) = known.as_mut().filter(|_| subject.len() <= SUBJECT_BYTES) {
                    if known.len() >= SUBJECTS {
                        known.clear();
                    }
                    known.insert((repo, commit.clone()), subject.clone());
                }
                found.insert(commit, subject);
            }
        }
        found
    }
}
