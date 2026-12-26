// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs of CI runs that take turns, since they have the same concurrency
//! group.

use slath_core::ids::{RepoId, RunId};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// Jobs of trusted and of external runs never share a group, or foreign
/// code could cancel a deployment by naming its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub repo_id: RepoId,
    pub trust: String,
    pub name: String,
}

/// A job of a group that hasn't finished.
#[derive(Debug, Clone)]
pub struct Member {
    pub id: Uuid,
    pub run_id: RunId,
    /// What started its run, and the run's number: the order of turns.
    pub triggered_at: OffsetDateTime,
    pub run_number: i32,
    pub state: String,
    pub cancel_in_progress: bool,
    pub is_stopping: bool,
}

/// The groups that the jobs of a run are or were in and in which some job
/// waits.
pub async fn with_waiting(tx: &mut sqlx::PgConnection, run: RunId) -> Result<Vec<Group>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT DISTINCT c.repo_id, c.trust, c.concurrency_group AS "name!"
           FROM ci_jobs c
           WHERE c.run_id = $1 AND c.concurrency_group IS NOT NULL AND EXISTS (
               SELECT 1 FROM ci_jobs o
               WHERE o.repo_id = c.repo_id AND o.concurrency_group = c.concurrency_group
                 AND o.finished_at IS NULL AND o.trust = c.trust AND o.state = 'waiting')"#,
        run.as_uuid()
    )
    .fetch_all(tx)
    .await?;
    let groups = rows.into_iter().map(|r| Group {
        repo_id: RepoId::from_uuid(r.repo_id),
        trust: r.trust,
        name: r.name,
    });
    Ok(groups.collect())
}

/// Holds a group until the transaction ends and returns its jobs, the
/// newest run last.
pub async fn lock(tx: &mut sqlx::PgConnection, group: &Group) -> Result<Vec<Member>, DbError> {
    sqlx::query_scalar!(
        "SELECT pg_advisory_xact_lock(
             hashtextextended('ci-job-group:' || $1::uuid::text || $2 || ':' || $3, 0))",
        group.repo_id.as_uuid(),
        group.trust,
        group.name
    )
    .fetch_one(&mut *tx)
    .await?;
    let rows = sqlx::query!(
        "SELECT c.id, c.run_id, r.triggered_at, r.number, c.state, c.cancel_in_progress,
             c.cancel_requested_at
         FROM ci_jobs c
         JOIN workflow_runs r ON r.id = c.run_id
         JOIN workflow_jobs j ON j.run_id = c.run_id AND j.key = c.key
             AND j.run_attempt = c.run_attempt
         WHERE c.repo_id = $1 AND c.trust = $2 AND c.concurrency_group = $3
           AND c.finished_at IS NULL
         ORDER BY r.triggered_at, r.number, j.position, c.position
         FOR UPDATE OF c",
        group.repo_id.as_uuid(),
        group.trust,
        group.name
    )
    .fetch_all(tx)
    .await?;
    let members = rows.into_iter().map(|r| Member {
        id: r.id,
        run_id: RunId::from_uuid(r.run_id),
        triggered_at: r.triggered_at,
        run_number: r.number,
        state: r.state,
        cancel_in_progress: r.cancel_in_progress,
        is_stopping: r.cancel_requested_at.is_some(),
    });
    Ok(members.collect())
}

/// Gives a job its turn: a runner can take it from now on.
pub async fn give_turn(tx: &mut sqlx::PgConnection, job: Uuid) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET state = 'queued', queued_at = now()
         WHERE id = $1 AND state = 'waiting'",
        job
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Stops jobs: at once if no runner has them yet.
pub async fn stop(tx: &mut sqlx::PgConnection, jobs: &[Uuid]) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET cancel_requested_at = now(),
             state = CASE state WHEN 'running' THEN state ELSE 'cancelled' END,
             finished_at = CASE state WHEN 'running' THEN NULL ELSE now() END
         WHERE id = ANY($1) AND finished_at IS NULL AND cancel_requested_at IS NULL",
        jobs
    )
    .execute(tx)
    .await?;
    Ok(())
}
