// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What runners tell about their machines. It's shown to those who manage
//! them, and nothing here goes the other way: limits, engine, and mode
//! belong to the machine.

use slath_db::runners::{self as db, Listed, Runner};
use slath_runner_protocol::{About, Check, Checks};

use crate::Services;
use crate::error::{Result, ServiceError};

/// More than `slath-runner doctor` has.
const MOST_CHECKS: usize = 50;

impl Services {
    /// Keeps what a runner tells each time it starts.
    pub async fn introduce_runner(&self, runner: &Runner, about: &About) -> Result<()> {
        let containers = about.containers.as_ref();
        let texts = containers.map(|c| [(&c.engine, 50), (&c.version, 50), (&c.image, 300)]);
        let are_texts = texts
            .into_iter()
            .flatten()
            .all(|(text, most)| is_line(text, most));
        if !are_texts || !is_line(&about.version, 50) || !(1..=1000).contains(&about.jobs) {
            let message = "This can’t be how a runner is set up.";
            return Err(ServiceError::invalid("about", "invalid", message));
        }
        let about = serde_json::to_value(about).map_err(ServiceError::internal)?;
        Ok(db::set_about(&self.pool, runner.id, &about).await?)
    }

    /// Keeps the results of the last `slath-runner doctor`.
    pub async fn keep_runner_checks(&self, runner: &Runner, found: &Checks) -> Result<()> {
        let is_code = |code: &str| {
            let is_fine = |b: u8| b.is_ascii_lowercase() || b == b'.' || b == b'_';
            is_line(code, 50) && code.bytes().all(is_fine)
        };
        let checks = &found.checks;
        if checks.len() > MOST_CHECKS || !checks.iter().all(|check| is_code(&check.code)) {
            let message = "These can’t be results of `slath-runner doctor`.";
            return Err(ServiceError::invalid("checks", "invalid", message));
        }
        let checks = serde_json::to_value(checks).map_err(ServiceError::internal)?;
        Ok(db::set_checks(&self.pool, runner.id, &checks).await?)
    }
}

fn is_line(text: &str, most: usize) -> bool {
    !text.is_empty() && text.chars().count() <= most && !text.chars().any(char::is_control)
}

/// How a runner is set up, if it has started since it can tell.
#[must_use]
pub fn about(runner: &Listed) -> Option<About> {
    serde_json::from_value(runner.about.clone()?).ok()
}

/// What `slath-runner doctor` found last.
#[must_use]
pub fn checks(runner: &Listed) -> Vec<Check> {
    let checks = runner.checks.clone();
    let checks = checks.and_then(|checks| serde_json::from_value(checks).ok());
    checks.unwrap_or_default()
}
