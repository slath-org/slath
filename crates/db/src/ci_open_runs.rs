// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runs that haven't ended, for lists that ask again every few seconds.

use slath_core::ids::{RepoId, RunId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;
use crate::ci_runs::{RunInfo, run_infos};

/// Those of the repositories, the longest one first. What waits for a person
/// comes last, since that can be for days.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repos: &[RepoId],
    limit: i64,
) -> Result<Vec<RunInfo>, DbError> {
    let repos: Vec<Uuid> = repos.iter().map(|repo| *repo.as_uuid()).collect();
    Ok(run_infos!(
        exec,
        "WHERE r.repo_id = ANY($1) AND r.finished_at IS NULL
         ORDER BY r.state = 'awaiting_approval',
             COALESCE(r.started_at, r.attempt_at, r.created_at), r.id LIMIT $2",
        &repos,
        limit,
    ))
}

/// How far a job of the file is, with all combinations of its matrix.
#[derive(Debug, Clone)]
pub struct JobProgress {
    pub run_id: RunId,
    pub key: String,
    pub needs: Vec<String>,
    /// Missing until all of it has ended.
    pub outcome: Option<String>,
    /// Of the first combination.
    pub started_at: Option<OffsetDateTime>,
    pub passed: i64,
    pub failed: i64,
    pub running: i64,
    pub waiting: i64,
}

/// The jobs of the newest attempts of the runs, in the order of their files.
pub async fn jobs(exec: impl PgExecutor<'_>, runs: &[RunId]) -> Result<Vec<JobProgress>, DbError> {
    let runs: Vec<Uuid> = runs.iter().map(|run| *run.as_uuid()).collect();
    let rows = sqlx::query!(
        r#"SELECT w.run_id, w.key, w.needs, w.outcome, min(j.started_at) AS started_at,
             count(*) FILTER (WHERE j.state = 'success') AS "passed!",
             count(*) FILTER (WHERE j.state IN ('failure', 'cancelled', 'error')) AS "failed!",
             count(*) FILTER (WHERE j.state = 'running') AS "running!",
             count(*) FILTER (WHERE j.state IN ('waiting', 'queued')) AS "waiting!"
         FROM workflow_jobs w
         LEFT JOIN ci_jobs j ON j.run_id = w.run_id AND j.key = w.key AND j.replaced_in IS NULL
         WHERE w.run_id = ANY($1) AND w.replaced_in IS NULL
         GROUP BY w.run_id, w.position, w.key, w.needs, w.outcome
         ORDER BY w.run_id, w.position"#,
        &runs
    )
    .fetch_all(exec)
    .await?;
    let rows = rows.into_iter().map(|r| JobProgress {
        run_id: RunId::from_uuid(r.run_id),
        key: r.key,
        needs: r.needs,
        outcome: r.outcome,
        started_at: r.started_at,
        passed: r.passed,
        failed: r.failed,
        running: r.running,
        waiting: r.waiting,
    });
    Ok(rows.collect())
}
