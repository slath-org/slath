// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long a run and its jobs may still take. It's a guess for people and
//! agents who wait; nothing else depends on it.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

pub use slath_ci::estimate::Left;
use slath_ci::estimate::{self, Job, Phase, Usual};
use slath_core::ids::{RepoId, RunId};
use slath_db::ci_runs::{JobInfo, RunInfo, TaskInfo};
use slath_db::ci_times::earlier;
use time::OffsetDateTime;

use crate::Services;
use crate::ci_run_access::RunDetails;
use crate::error::Result;

/// How long the jobs of a workflow usually take.
#[derive(Debug, Clone, Default)]
pub struct Times {
    /// By the key of the job and the values of its matrix.
    jobs: HashMap<(String, Option<String>), Usual>,
    /// By the key alone: from the first start to the last end.
    whole: HashMap<String, Usual>,
    /// For a runner.
    wait: i64,
}

/// What's known of the end of a job that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expected {
    pub left: Left,
    /// How long it usually takes, in seconds.
    pub usual: i64,
}

/// The times for runs that go on. They come from earlier runs, so they stay
/// for as long as a run does, and its page asks every few seconds.
#[derive(Default)]
pub struct TimesCache {
    entries: Mutex<HashMap<RunId, Arc<Times>>>,
}

/// Runs kept per instance.
const CACHE_ENTRIES: usize = 1000;

impl Services {
    pub(crate) async fn usual_times(&self, repo: RepoId, run: &RunInfo) -> Result<Arc<Times>> {
        if run.finished_at.is_some() {
            return Ok(Arc::default());
        }
        let entries = self.times_cache.entries.lock();
        if let Some(known) = entries.ok().and_then(|all| all.get(&run.id).cloned()) {
            return Ok(known);
        }
        let mut waited = Vec::new();
        let mut jobs: HashMap<_, Vec<i64>> = HashMap::new();
        let mut whole: HashMap<_, Vec<i64>> = HashMap::new();
        for job in earlier(&self.pool, repo, run).await? {
            if job.is_whole {
                waited.push(job.waited);
                whole.entry(job.key).or_default().push(job.took);
            } else {
                let place = (job.key, job.matrix);
                jobs.entry(place).or_default().push(job.took);
            }
        }
        let times = Arc::new(Times {
            jobs: usual(jobs),
            whole: usual(whole),
            wait: Usual::of(&waited).map_or(0, |usual| usual.median),
        });
        if let Ok(mut entries) = self.times_cache.entries.lock() {
            if entries.len() >= CACHE_ENTRIES {
                entries.clear();
            }
            entries.insert(run.id, times.clone());
        }
        Ok(times)
    }
}

fn usual<K: Eq + Hash>(took: HashMap<K, Vec<i64>>) -> HashMap<K, Usual> {
    let known = took.into_iter();
    known
        .filter_map(|(job, times)| Some((job, Usual::of(&times)?)))
        .collect()
}

impl Times {
    /// Nothing if it doesn't run, or if too few have before.
    pub fn of_job(&self, task: &TaskInfo, now: OffsetDateTime) -> Option<Expected> {
        let started = task.started_at.filter(|_| task.finished_at.is_none())?;
        let place = (task.key.clone(), task.matrix.clone());
        let usual = *self.jobs.get(&place)?;
        Some(Expected {
            left: estimate::of_job(usual, passed(started, now)),
            usual: usual.median,
        })
    }

    /// What's left of a run that runs. Jobs that may still be skipped count.
    pub fn of_run(&self, details: &RunDetails, now: OffsetDateTime) -> Option<Left> {
        let RunDetails { run, jobs, .. } = details;
        if run.state != "running" || run.cancel_requested_at.is_some() {
            return None;
        }
        let place = |key: &String| jobs.iter().position(|(job, _)| job.key == *key);
        let all = jobs.iter().map(|(job, tasks)| Job {
            phase: phase((job, tasks), now),
            usual: self.whole.get(&job.key).copied(),
            needs: job.needs.iter().filter_map(place).collect(),
        });
        let all: Vec<Job> = all.collect();
        estimate::of_run(&all, self.wait)
    }
}

fn passed(started: OffsetDateTime, now: OffsetDateTime) -> i64 {
    (now - started).whole_seconds().max(0)
}

fn phase((job, tasks): (&JobInfo, &[TaskInfo]), now: OffsetDateTime) -> Phase {
    let started = tasks.iter().filter_map(|task| task.started_at).min();
    match started {
        _ if job.outcome.is_some() => Phase::Over,
        Some(started) => Phase::Running(passed(started, now)),
        None => Phase::Waiting,
    }
}
