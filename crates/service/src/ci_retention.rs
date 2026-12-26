// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Removing old CI runs, with their logs and the refs that kept their
//! commits. What they reported stays with the commits.

use std::collections::{BTreeMap, HashSet};

use slath_core::ids::{RepoId, RunId};
use slath_git::refs::{ci_run_pins, remove_ci_run_pins};
use time::{Duration, OffsetDateTime};

use crate::Services;
use crate::error::{Result, ServiceError};

/// How many are removed or looked up at once.
const MANY: usize = 500;

impl Services {
    /// Removes the runs that ended longer ago than `ci.run_retention_days`,
    /// and those that nobody has approved for so long. Returns how many.
    pub async fn purge_ci_runs(&self) -> Result<usize> {
        let days = i32::try_from(self.config.ci.run_retention_days).unwrap_or(i32::MAX);
        let mut count = 0;
        let mut repos: BTreeMap<RepoId, HashSet<RunId>> = BTreeMap::new();
        loop {
            let gone = slath_db::ci_runs::purge(&self.pool, days, MANY).await?;
            count += gone.len();
            let is_last = gone.len() < MANY;
            for (repo, run) in gone {
                repos.entry(repo).or_default().insert(run);
            }
            if is_last {
                break;
            }
        }
        for (repo, gone) in repos {
            if let Err(e) = self.remove_old_pins(repo, &gone).await {
                // The next run that's removed there takes them along.
                tracing::warn!(repo = %repo, error = %e, "removing the refs of old CI runs failed");
            }
        }
        self.remove_old_logs().await?;
        Ok(count)
    }

    /// Removes the refs of the runs that are gone now, and of older ones that
    /// were left. The server may have stopped after it removed or before it
    /// stored a run.
    async fn remove_old_pins(&self, repo: RepoId, gone: &HashSet<RunId>) -> Result<()> {
        let dir = self.repo_path(repo);
        let pins = ci_run_pins(&self.runner, &dir).await;
        let mut pins = pins.map_err(ServiceError::internal)?;
        let runs: Vec<RunId> = pins.iter().map(|(run, _)| *run).collect();
        let known = self.known_runs(&runs).await?;
        // The ref is there before the run is.
        let recently = OffsetDateTime::now_utc() - Duration::DAY;
        let is_left = |run: RunId| !known.contains(&run) && is_before(run, recently);
        pins.retain(|(run, _)| gone.contains(run) || is_left(*run));
        remove_ci_run_pins(&self.runner, &dir, &pins)
            .await
            .map_err(ServiceError::internal)
    }

    /// Removes the logs of runs that aren't there anymore, also of those
    /// whose repository was deleted.
    async fn remove_old_logs(&self) -> Result<()> {
        let logs = self.config.storage.data_dir.join("ci").join("logs");
        let mut directory = match tokio::fs::read_dir(&logs).await {
            Ok(directory) => directory,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(ServiceError::internal(e)),
        };
        let mut runs: Vec<RunId> = Vec::new();
        while let Some(entry) = directory
            .next_entry()
            .await
            .map_err(ServiceError::internal)?
        {
            let name = entry.file_name();
            runs.extend(name.to_str().and_then(|name| name.parse::<RunId>().ok()));
        }
        for runs in runs.chunks(MANY) {
            // A run is there before its first log.
            let known = self.known_runs(runs).await?;
            for run in runs.iter().filter(|run| !known.contains(run)) {
                let removed = tokio::fs::remove_dir_all(logs.join(run.to_string())).await;
                if let Err(e) = removed {
                    tracing::warn!(run = %run, error = %e, "removing the logs of a CI run failed");
                }
            }
        }
        Ok(())
    }

    async fn known_runs(&self, runs: &[RunId]) -> Result<HashSet<RunId>> {
        let known = slath_db::ci_runs::existing(&self.pool, runs).await?;
        Ok(known.into_iter().collect())
    }
}

/// Whether a run's ID, which contains the time, is older.
fn is_before(run: RunId, time: OffsetDateTime) -> bool {
    let made = run.as_uuid().get_timestamp().map(|made| made.to_unix().0);
    made.and_then(|made| i64::try_from(made).ok())
        .is_some_and(|made| made < time.unix_timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_knows_when_it_was_made() {
        let now = OffsetDateTime::now_utc();
        let run = RunId::from_uuid(uuid::Uuid::now_v7());
        assert!(is_before(run, now + Duration::MINUTE));
        assert!(!is_before(run, now - Duration::MINUTE));
        // Another kind of ID has no time, so nothing is removed.
        assert!(!is_before(RunId::from_uuid(uuid::Uuid::nil()), now));
    }
}
