// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test jobs of runners. Each runner has at most its last one.

use serde_json::Value;
use slath_core::ids::RunnerId;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone)]
pub struct Test {
    pub state: String,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    pub message: Option<String>,
    /// As in `ci_jobs`.
    pub steps: Value,
    pub log: String,
}

/// Queues one in place of the last, unless that still waits or runs.
pub async fn queue(exec: impl PgExecutor<'_>, runner: RunnerId) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "INSERT INTO runner_tests AS t (runner_id) VALUES ($1)
         ON CONFLICT (runner_id) DO UPDATE SET state = 'queued', created_at = now(),
             task_id = NULL, started_at = NULL, last_report_at = NULL, finished_at = NULL,
             message = NULL, steps = '[]', log_rows = 0, log = ''
         WHERE t.state NOT IN ('queued', 'running')",
        runner.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn get(exec: impl PgExecutor<'_>, runner: RunnerId) -> Result<Option<Test>, DbError> {
    let test = sqlx::query_as!(
        Test,
        "SELECT state, created_at, started_at, finished_at, message, steps, log
         FROM runner_tests WHERE runner_id = $1",
        runner.as_uuid()
    );
    Ok(test.fetch_optional(exec).await?)
}

/// Gives the runner the test that waits for it, as this task. One that's
/// disabled gets none.
pub async fn take(
    exec: impl PgExecutor<'_>,
    runner: RunnerId,
    task: Uuid,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE runner_tests t SET state = 'running', task_id = $2, started_at = now(),
             last_report_at = now()
         FROM runners r
         WHERE t.runner_id = $1 AND t.state = 'queued' AND r.id = t.runner_id
           AND NOT r.is_disabled",
        runner.as_uuid(),
        task
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// How far a test is, for the next report about it.
#[derive(Debug)]
pub struct Reported {
    pub is_finished: bool,
    pub steps: Value,
    pub log_rows: i64,
    pub log_size: i32,
}

/// The test with this task, until the end of the transaction only for this
/// report.
pub async fn lock(
    tx: &mut sqlx::PgConnection,
    task: Uuid,
    runner: RunnerId,
) -> Result<Option<Reported>, DbError> {
    let test = sqlx::query_as!(
        Reported,
        r#"SELECT finished_at IS NOT NULL AS "is_finished!", steps, log_rows,
             octet_length(log) AS "log_size!"
         FROM runner_tests WHERE task_id = $1 AND runner_id = $2 FOR UPDATE"#,
        task,
        runner.as_uuid()
    );
    Ok(test.fetch_optional(tx).await?)
}

/// What a report adds; `end` is the state and the message, once it has one.
pub struct News<'a> {
    pub steps: &'a Value,
    pub log_rows: i64,
    pub log: &'a str,
    pub end: Option<(&'a str, Option<&'a str>)>,
}

pub async fn store(
    tx: &mut sqlx::PgConnection,
    task: Uuid,
    news: &News<'_>,
) -> Result<(), DbError> {
    let (state, message) = news.end.unzip();
    sqlx::query!(
        "UPDATE runner_tests SET steps = $2, log_rows = $3, log = log || $4,
             last_report_at = now(), state = COALESCE($5, state), message = $6,
             finished_at = CASE WHEN $5::text IS NOT NULL THEN now() END
         WHERE task_id = $1",
        task,
        news.steps,
        news.log_rows,
        news.log,
        state,
        message.flatten()
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Ends those whose runner has said nothing for so long.
pub async fn lose(exec: impl PgExecutor<'_>, idle_seconds: f64) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE runner_tests SET state = 'error', finished_at = now(), task_id = NULL,
             message = 'The runner stopped reporting.'
         WHERE state = 'running' AND last_report_at < now() - make_interval(secs => $1)",
        idle_seconds
    )
    .execute(exec)
    .await?;
    Ok(())
}
