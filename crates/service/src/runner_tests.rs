// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setting up a runner on one page: finding the runner that used a token,
//! and a test job that needs neither a repository nor a workflow file.

use std::collections::BTreeMap;

use slath_auth::token::{self, CredentialKind};
use slath_core::authz::Subject;
use slath_core::ids::RunnerId;
pub use slath_db::runner_tests::Test;
use slath_db::runner_tests::{self as db, News};
use slath_db::runners::{Listed, Runner};
use slath_runner_protocol::report::{Answer, Progress, Refused, Report, Row, StepState, Then};
use slath_runner_protocol::{Action, Job, Limits, Secret, Shell, Step, Task, Trust};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::ci_reports::state_and_message;
use crate::error::{Result, ServiceError};
use crate::runners::{RunnerScope, target};

/// Long enough to load a large image.
const SECONDS: u64 = 15 * 60;
const LOG_BYTES: u64 = 32 * 1024;

/// The names and scripts of its steps. They tell the server nothing about
/// the machine but its system.
const STEPS: [(&str, &str); 2] = [
    (
        "Write a file",
        "echo 'Slath can run jobs here.' > hello.txt",
    ),
    ("Read it in the next step", "cat hello.txt\nuname -srm"),
];

/// How far somebody is with setting up a runner.
#[derive(Debug)]
pub enum Setup {
    /// Nothing has used the token yet, and it's valid until then.
    Waiting(OffsetDateTime),
    Registered(Box<Listed>),
    /// The token has expired, or the runner was deleted.
    Gone,
}

impl Services {
    pub async fn runner_setup(
        &self,
        by: &Subject,
        of: RunnerScope<'_>,
        registration: Uuid,
    ) -> Result<Setup> {
        let scope = self.managed_runners(by, of).await?;
        if let Some(id) = slath_db::runners::registered(&self.pool, scope, registration).await? {
            let runner = self.one_runner(scope, id).await?;
            return Ok(Setup::Registered(Box::new(runner)));
        }
        let until = slath_db::runners::registration_until(&self.pool, scope, registration).await?;
        Ok(until.map_or(Setup::Gone, Setup::Waiting))
    }

    /// Queues a test job for exactly this runner. One that still waits or
    /// runs stays as it is.
    pub async fn test_runner(&self, by: &Subject, of: RunnerScope<'_>, id: RunnerId) -> Result<()> {
        let scope = self.managed_runners(by, of).await?;
        let runner = self.one_runner(scope, id).await?.runner;
        let refuse = |code, why: &str| Err(ServiceError::invalid("test", code, why));
        if runner.is_disabled {
            return refuse(
                "disabled",
                "It gets no jobs, so it gets no test job either.",
            );
        }
        if runner.is_ephemeral {
            return refuse(
                "ephemeral",
                "It’s there for one job only, so a test job isn’t possible.",
            );
        }
        if db::queue(&self.pool, id).await? {
            let data = serde_json::json!({"runner": id.to_string(), "name": runner.name});
            self.audit(by, "runner.test", target(scope), data).await;
            self.ci_news.spread();
        }
        Ok(())
    }

    pub async fn runner_test(
        &self,
        by: &Subject,
        of: RunnerScope<'_>,
        id: RunnerId,
    ) -> Result<Option<Test>> {
        let scope = self.managed_runners(by, of).await?;
        self.one_runner(scope, id).await?;
        Ok(db::get(&self.pool, id).await?)
    }

    /// The test that waits for this runner.
    pub(crate) async fn take_test(&self, runner: &Runner) -> Result<Option<Task>> {
        let id = Uuid::now_v7();
        if !db::take(&self.pool, runner.id, id).await? {
            return Ok(None);
        }
        // It's stored nowhere, so it opens nothing.
        let token =
            token::new_credential(CredentialKind::JobToken).map_err(ServiceError::internal)?;
        let steps = STEPS.into_iter().map(|(name, script)| Step {
            id: None,
            name: Some(name.to_owned()),
            condition: None,
            env: Vec::new(),
            continue_on_error: None,
            timeout_minutes: None,
            action: Action::Run {
                script: script.to_owned(),
                shell: Some(Shell::Sh),
                working_directory: None,
            },
        });
        let job = Job {
            id: "test".to_owned(),
            name: "Test job".to_owned(),
            container: None,
            services: Vec::new(),
            env: Vec::new(),
            outputs: Vec::new(),
            steps: steps.collect(),
        };
        let limits = &self.config.limits;
        Ok(Some(Task {
            id: id.to_string(),
            trust: Trust::Trusted,
            job,
            contexts: BTreeMap::new(),
            secrets: BTreeMap::new(),
            token: Secret::new(token.expose().as_str()),
            identity: None,
            limits: Limits {
                seconds: SECONDS,
                log_bytes: LOG_BYTES,
                output_bytes: limits.ci_output_bytes.0,
                report_bytes: limits.ci_report_bytes.0,
            },
            script_inputs: Vec::new(),
        }))
    }

    /// Takes what's new in a report about a test, by the same rules as for
    /// jobs.
    pub(crate) async fn report_test(
        &self,
        runner: &Runner,
        task: Uuid,
        report: Report,
    ) -> Result<Answer> {
        let answer = |next_row, then| Ok(Answer { next_row, then });
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(test) = db::lock(&mut tx, task, runner.id).await? else {
            return answer(report.from, Then::Drop);
        };
        let mut progress = Progress::new(STEPS.len());
        progress.rows = u64::try_from(test.log_rows).unwrap_or(0);
        let steps = states(&test.steps)?;
        if !steps.is_empty() {
            progress.steps = steps;
        }
        if test.is_finished {
            return answer(progress.rows, Then::Continue);
        }
        let rows = match progress.accept(report) {
            Ok(rows) => rows,
            Err(Refused::Gap) => return answer(progress.rows, Then::Continue),
            Err(unknown @ Refused::UnknownStep(_)) => {
                let why = format!("This isn’t possible: {unknown}.");
                return Err(ServiceError::invalid("steps", "unknown", why));
            }
        };
        let end = progress.end;
        let end = end.map(|end| state_and_message(end.result, end.message));
        let news = News {
            steps: &serde_json::to_value(&progress.steps).map_err(ServiceError::internal)?,
            log_rows: i64::try_from(progress.rows).unwrap_or(i64::MAX),
            log: &text(&rows, u64::try_from(test.log_size).unwrap_or(0)),
            end: end.as_ref().map(|(state, why)| (*state, why.as_deref())),
        };
        db::store(&mut tx, task, &news).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        answer(progress.rows, Then::Continue)
    }
}

fn states(steps: &serde_json::Value) -> Result<Vec<StepState>> {
    serde_json::from_value(steps.clone()).map_err(ServiceError::internal)
}

/// The names of a test's steps, and how each went.
#[must_use]
pub fn steps(test: &Test) -> Vec<(&'static str, StepState)> {
    let states = states(&test.steps).unwrap_or_default().into_iter();
    let states = states.chain(std::iter::repeat(StepState::Waiting));
    let names = STEPS.iter().map(|(name, _)| *name);
    names.zip(states).collect()
}

/// The rows as lines, as long as there's room after so many bytes. The
/// runner cuts it off itself; this is for one that doesn't.
fn text(rows: &[Row], mut size: u64) -> String {
    let mut text = String::new();
    for row in rows {
        size = size.saturating_add(row.text.len() as u64 + 1);
        if size > LOG_BYTES * 2 {
            break;
        }
        let is_shown = |c: &char| *c == '\t' || !c.is_control();
        text.extend(row.text.chars().filter(is_shown));
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_keeps_only_so_much_text() {
        let row = |text: &str| Row {
            at_ms: 0,
            step: None,
            text: text.to_owned(),
        };
        assert_eq!(text(&[row("a\0\u{1b}[1m\tb"), row("")], 0), "a[1m\tb\n\n");
        assert_eq!(text(&[row("a"), row("b")], LOG_BYTES * 2 - 2), "a\n");
        let long = row(&"x".repeat(16 * 1024));
        let many = vec![long; 10];
        assert_eq!(text(&many, 0).len(), 3 * (16 * 1024 + 1));
    }
}
