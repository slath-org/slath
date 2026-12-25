// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which runner gets which job.

use serde_json::Value;
use slath_core::ids::{RunId, RunnerId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;

/// Assignments happen one after the other: each counts the running jobs.
const LOCK: i64 = 0x736c_6174_685f_6369;

/// Notes that a runner asks for work, and its version.
pub async fn seen(
    exec: impl PgExecutor<'_>,
    runner: RunnerId,
    version: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE runners SET last_seen_at = now(), version = $2 WHERE id = $1",
        runner.as_uuid(),
        version
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The job that's next for a runner, if there is one. Repositories take
/// turns: one with fewer running jobs goes first, then the one that has
/// waited the longest, and none has more than `most_per_repo`.
///
/// Many jobs may be waiting, so this looks into one repository after the
/// other and stops at the first with a job for the runner.
pub async fn next_job(
    exec: impl PgExecutor<'_>,
    runner: RunnerId,
    most_per_repo: i64,
) -> Result<Option<Uuid>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"WITH RECURSIVE me AS (
             SELECT repo_id, org_id, labels, accepts_external AND mode = 'container' AS external
             FROM runners WHERE id = $1 AND NOT is_disabled
               AND NOT (is_ephemeral AND EXISTS (SELECT 1 FROM ci_jobs WHERE runner_id = $1))
         ), waiting AS (
             (SELECT repo_id FROM ci_jobs WHERE state = 'queued' ORDER BY repo_id LIMIT 1)
             UNION ALL
             SELECT following.repo_id FROM waiting q CROSS JOIN LATERAL (
                 SELECT repo_id FROM ci_jobs WHERE state = 'queued' AND repo_id > q.repo_id
                 ORDER BY repo_id LIMIT 1
             ) following
         )
         SELECT first.id AS "id!" FROM (
             SELECT q.repo_id, me.labels, me.external FROM me CROSS JOIN waiting q
             JOIN repositories r ON r.id = q.repo_id AND r.state = 'active'
             LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
             CROSS JOIN LATERAL (
                 SELECT count(*) AS jobs FROM ci_jobs
                 WHERE repo_id = q.repo_id AND state = 'running'
             ) busy
             CROSS JOIN LATERAL (
                 SELECT queued_at FROM ci_jobs WHERE repo_id = q.repo_id AND state = 'queued'
                 ORDER BY queued_at LIMIT 1
             ) oldest
             WHERE busy.jobs < $2 AND (me.repo_id IS NULL OR me.repo_id = q.repo_id)
               AND (me.org_id IS NULL OR me.org_id = o.id)
             ORDER BY busy.jobs, oldest.queued_at, q.repo_id OFFSET 0
         ) turn
         CROSS JOIN LATERAL (
             SELECT j.id FROM ci_jobs j
             WHERE j.repo_id = turn.repo_id AND j.state = 'queued'
               AND j.labels <@ turn.labels AND (j.trust = 'trusted' OR turn.external)
               AND NOT EXISTS (
                   SELECT 1 FROM workflow_jobs w
                   WHERE w.run_id = j.run_id AND w.key = j.key AND w.max_parallel <= (
                       SELECT count(*) FROM ci_jobs c
                       WHERE c.repo_id = j.repo_id AND c.state = 'running'
                         AND c.run_id = j.run_id AND c.key = j.key))
             ORDER BY j.queued_at, j.position, j.id LIMIT 1
         ) first
         LIMIT 1"#,
        runner.as_uuid(),
        most_per_repo
    )
    .fetch_optional(exec)
    .await?)
}

/// Lets nobody else assign jobs until the transaction ends. What's
/// [next](next_job) stays so, unless the job is cancelled.
pub async fn lock_assignment(exec: impl PgExecutor<'_>) -> Result<(), DbError> {
    sqlx::query!("SELECT pg_advisory_xact_lock($1)", LOCK)
        .execute(exec)
        .await?;
    Ok(())
}

/// Gives a job to a runner, unless it has just been cancelled.
pub async fn assign(
    exec: impl PgExecutor<'_>,
    job: Uuid,
    runner: RunnerId,
    task: Uuid,
    token_hash: &[u8],
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE ci_jobs SET state = 'running', attempt = attempt + 1, runner_id = $2,
             task_id = $3, token_hash = $4, started_at = now(), last_report_at = now()
         WHERE id = $1 AND state = 'queued'",
        job,
        runner.as_uuid(),
        task,
        token_hash
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// What a runner needs to know about a job.
#[derive(Debug)]
pub struct Assigned {
    pub run_id: RunId,
    pub run_number: i32,
    pub workflow_name: String,
    /// Those of the run.
    pub contexts: Value,
    pub key: String,
    /// The result and outputs of the jobs that it needs.
    pub needs: Value,
    pub matrix: Option<Value>,
    pub strategy: Value,
    pub payload: Value,
    pub trust: String,
    pub timeout_minutes: i32,
}

pub async fn assigned(exec: impl PgExecutor<'_>, job: Uuid) -> Result<Assigned, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.run_id, r.number, r.workflow_name, r.contexts, j.key, j.matrix, j.strategy,
             j.payload, j.trust, j.timeout_minutes,
             (SELECT coalesce(jsonb_object_agg(n.key,
                  jsonb_build_object('result', n.outcome, 'outputs', n.outputs)), '{}')
              FROM workflow_jobs n WHERE n.run_id = j.run_id AND n.key = ANY(w.needs)) AS "needs!"
         FROM ci_jobs j
         JOIN workflow_runs r ON r.id = j.run_id
         JOIN workflow_jobs w ON w.run_id = j.run_id AND w.key = j.key
         WHERE j.id = $1"#,
        job
    )
    .fetch_one(exec)
    .await?;
    Ok(Assigned {
        run_id: RunId::from_uuid(row.run_id),
        run_number: row.number,
        workflow_name: row.workflow_name,
        contexts: row.contexts,
        key: row.key,
        needs: row.needs,
        matrix: row.matrix,
        strategy: row.strategy,
        payload: row.payload,
        trust: row.trust,
        timeout_minutes: row.timeout_minutes,
    })
}
