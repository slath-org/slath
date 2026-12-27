// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whether there are enough runners, for those who manage them.

use slath_core::authz::Subject;
pub use slath_db::ci_waits::{Stuck, Waits, Why};
use slath_db::ci_waits::{stuck, waits};

use crate::Services;
use crate::error::Result;
use crate::runners::RunnerScope;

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
    pub async fn runner_health(&self, by: &Subject, of: RunnerScope<'_>) -> Result<Health> {
        let scope = self.managed_runners(by, of).await?;
        let (day, hours) = waits(&self.pool, scope).await?;
        let stuck = stuck(&self.pool, scope).await?;
        Ok(Health { day, hours, stuck })
    }
}
