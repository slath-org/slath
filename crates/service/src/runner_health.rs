// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whether there are enough runners, and what each has worked on, for those
//! who manage them.

use std::collections::HashMap;

use slath_core::authz::Subject;
use slath_core::ids::{RepoId, RunnerId};
pub use slath_db::ci_waits::{KnownJob, RunnerJob, Stuck, Unfinished, Waits, Why};
use slath_db::ci_waits::{of_runner, stuck, unfinished, waits};
use slath_db::runners::Listed;
use slath_git::object::ObjectId;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::runners::RunnerScope;
use crate::search::viewer;

/// How many jobs of a runner are shown at most.
const MOST_JOBS: i64 = 200;

/// How long the jobs of a repository, an organization, or the instance
/// waited in the last 24 hours, and which can't get a runner. Repositories
/// aren't named: an administrator doesn't see every one.
#[derive(Debug, Clone)]
pub struct Health {
    pub day: Waits,
    /// By how many hours ago the jobs started, 0 to 23. Hours in which none
    /// did are missing.
    pub hours: Vec<(i32, Waits)>,
    pub stuck: Vec<Stuck>,
}

impl Services {
    /// How many jobs wait and run on the whole server, for its metrics.
    pub async fn unfinished_jobs(&self) -> Result<Unfinished> {
        Ok(unfinished(&self.pool).await?)
    }

    pub async fn runner_health(&self, by: &Subject, of: RunnerScope<'_>) -> Result<Health> {
        let scope = self.managed_runners(by, of).await?;
        let (day, hours) = waits(&self.pool, scope).await?;
        let stuck = stuck(&self.pool, scope).await?;
        Ok(Health { day, hours, stuck })
    }

    /// A runner and its jobs of the last 24 hours, the newest first. Whoever
    /// manages it may not see every repository, so some have no names.
    pub async fn ci_runner(
        &self,
        by: &Subject,
        of: RunnerScope<'_>,
        id: RunnerId,
    ) -> Result<(Listed, Vec<RunnerJob>)> {
        let scope = self.managed_runners(by, of).await?;
        let runner = self.one_runner(scope, id).await?;
        let mut jobs = of_runner(&self.pool, id, &viewer(by), MOST_JOBS).await?;
        let mut hidden: HashMap<(RepoId, String), bool> = HashMap::new();
        for job in &mut jobs {
            let Some(known) = &job.known else { continue };
            let at = (known.repo_id, known.commit_oid.clone());
            let is_hidden = match hidden.get(&at) {
                Some(is_hidden) => *is_hidden,
                None => {
                    let commit =
                        ObjectId::parse(&known.commit_oid).map_err(ServiceError::internal)?;
                    let is_hidden = self
                        .content_trust_hides_commit(by, known.repo_id, &commit)
                        .await?;
                    hidden.insert(at, is_hidden);
                    is_hidden
                }
            };
            if is_hidden {
                job.known = None;
            }
        }
        Ok((runner, jobs))
    }
}
