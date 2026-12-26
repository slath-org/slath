// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What is known about CI jobs behind failed statuses.

use serde_json::Value;
use slath_core::ids::{RepoId, RunId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;

/// The job behind a status.
#[derive(Debug, Clone)]
pub struct FailedTask {
    pub id: Uuid,
    pub run_id: RunId,
    /// Of its run.
    pub number: i32,
    pub context: String,
    /// Why it ended as it did, if no step says it.
    pub message: Option<String>,
    pub step_names: Vec<String>,
    /// As its runner has reported them.
    pub steps: Value,
    pub log_bytes: i64,
    pub log_rows: i64,
}

/// The jobs with these contexts in the newest attempts of these runs, of
/// which each pair belongs together.
pub async fn tasks(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    (runs, contexts): (&[i32], &[String]),
) -> Result<Vec<FailedTask>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT j.id, j.run_id, r.number, j.context, j.message, j.step_names, j.steps,
             j.log_size, j.log_rows
         FROM unnest($2::int[], $3::text[]) AS w (number, context)
         JOIN workflow_runs r ON r.repo_id = $1 AND r.number = w.number
         JOIN ci_jobs j ON j.run_id = r.id AND j.context = w.context AND j.replaced_in IS NULL"#,
        repo.as_uuid(),
        runs,
        contexts
    )
    .fetch_all(exec)
    .await?;
    let tasks = rows.into_iter().map(|r| FailedTask {
        id: r.id,
        run_id: RunId::from_uuid(r.run_id),
        number: r.number,
        context: r.context,
        message: r.message,
        step_names: r.step_names,
        steps: r.steps,
        log_bytes: r.log_size,
        log_rows: r.log_rows,
    });
    Ok(tasks.collect())
}
