// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! When the workflows with a schedule are due.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// One time in a workflow's `on.schedule`.
#[derive(Debug, Clone)]
pub struct Schedule {
    pub repo_id: RepoId,
    pub workflow_path: String,
    pub cron: String,
    pub next_at: OffsetDateTime,
    /// Whether the repository can run anything now.
    pub is_active: bool,
}

/// Holds a repository's schedules until the transaction ends, so that of
/// two that read them from the files the later one has the last word.
pub async fn lock(tx: &mut sqlx::PgConnection, repo: RepoId) -> Result<(), DbError> {
    sqlx::query_scalar!(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci-schedules:' || $1::uuid::text, 0))",
        repo.as_uuid()
    )
    .fetch_one(tx)
    .await?;
    Ok(())
}

pub async fn has_any(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM workflow_schedules WHERE repo_id = $1) AS "any!""#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// Makes `now` (path, schedule, and when it's due) the schedules of a
/// repository. Those it had already keep their time.
pub async fn replace(
    tx: &mut sqlx::PgConnection,
    repo: RepoId,
    now: &[(String, String, OffsetDateTime)],
) -> Result<(), DbError> {
    let paths: Vec<String> = now.iter().map(|(path, _, _)| path.clone()).collect();
    let crons: Vec<String> = now.iter().map(|(_, cron, _)| cron.clone()).collect();
    let times: Vec<OffsetDateTime> = now.iter().map(|(_, _, at)| *at).collect();
    sqlx::query!(
        "DELETE FROM workflow_schedules s
         WHERE repo_id = $1 AND NOT EXISTS (
             SELECT 1 FROM unnest($2::text[], $3::text[]) AS n (path, cron)
             WHERE n.path = s.workflow_path AND n.cron = s.cron)",
        repo.as_uuid(),
        &paths,
        &crons
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO workflow_schedules (repo_id, workflow_path, cron, next_at)
         SELECT $1, path, cron, at
         FROM unnest($2::text[], $3::text[], $4::timestamptz[]) AS n (path, cron, at)
         ON CONFLICT DO NOTHING",
        repo.as_uuid(),
        &paths,
        &crons,
        &times
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Up to `most` schedules that are due, locked. Those that somebody else is
/// working on are left out.
pub async fn due(
    tx: &mut sqlx::PgConnection,
    now: OffsetDateTime,
    most: i64,
) -> Result<Vec<Schedule>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT s.repo_id, s.workflow_path, s.cron, s.next_at, r.state = 'active' AS "is_active!"
           FROM workflow_schedules s JOIN repositories r ON r.id = s.repo_id
           WHERE s.next_at <= $1
           ORDER BY s.next_at LIMIT $2
           FOR UPDATE OF s SKIP LOCKED"#,
        now,
        most
    )
    .fetch_all(tx)
    .await?;
    let schedules = rows.into_iter().map(|r| Schedule {
        repo_id: RepoId::from_uuid(r.repo_id),
        workflow_path: r.workflow_path,
        cron: r.cron,
        next_at: r.next_at,
        is_active: r.is_active,
    });
    Ok(schedules.collect())
}

/// Sets when a schedule is due again; without a time it never is, and goes.
pub async fn set_next(
    tx: &mut sqlx::PgConnection,
    schedule: &Schedule,
    next: Option<OffsetDateTime>,
) -> Result<(), DbError> {
    let repo = schedule.repo_id.as_uuid();
    let (path, cron) = (&schedule.workflow_path, &schedule.cron);
    match next {
        Some(next) => {
            sqlx::query!(
                "UPDATE workflow_schedules SET next_at = $4
                 WHERE repo_id = $1 AND workflow_path = $2 AND cron = $3",
                repo,
                path,
                cron,
                next
            )
            .execute(tx)
            .await?
        }
        None => {
            sqlx::query!(
                "DELETE FROM workflow_schedules
                 WHERE repo_id = $1 AND workflow_path = $2 AND cron = $3",
                repo,
                path,
                cron
            )
            .execute(tx)
            .await?
        }
    };
    Ok(())
}

/// Whether a run that a schedule of the workflow started hasn't finished.
/// One that waits for approval only counts for the same commit, or it would
/// hold up what comes after it until somebody looks.
pub async fn is_running(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    workflow_path: &str,
    commit: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM workflow_runs
             WHERE repo_id = $1 AND finished_at IS NULL
               AND workflow_path = $2 AND event = 'schedule'
               AND (state <> 'awaiting_approval' OR commit_oid = $3)) AS "any!""#,
        repo.as_uuid(),
        workflow_path,
        commit
    )
    .fetch_one(exec)
    .await?)
}
