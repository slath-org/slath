// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs, the jobs of their workflow files, and the jobs that runners get
//! for them. What starts and when is decided by the caller, who holds the
//! run's lock ([`lock`]) while changing how far it is.

use serde::Serialize;
use serde_json::Value;
use slath_core::ids::{RepoId, RunId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// A new run of one workflow file.
#[derive(Debug, Clone)]
pub struct NewRun<'a> {
    pub repo_id: RepoId,
    /// What started it. The same trigger starts a file only once.
    pub trigger_key: &'a str,
    pub workflow_path: &'a str,
    /// As the names of statuses have it.
    pub workflow_name: &'a str,
    pub workflow_blob_oid: &'a str,
    pub commit_oid: &'a str,
    /// Full name of the branch or tag.
    pub ref_name: &'a [u8],
    pub event: &'a str,
    pub actor_id: Option<UserId>,
    /// The merge request and its revision.
    pub mr: Option<(Uuid, i32)>,
    /// `trusted` or `external`.
    pub trust: &'a str,
    /// What expressions can read. Never secrets.
    pub contexts: &'a Value,
    pub state: &'a str,
    /// Why it can't run, for the state `error`.
    pub error: Option<&'a str>,
}

/// A job of a workflow file, with the jobs it needs.
#[derive(Debug, Clone, Serialize)]
pub struct NewFileJob<'a> {
    pub key: &'a str,
    pub needs: &'a [String],
}

/// A job for a runner.
#[derive(Debug, Clone, Serialize)]
pub struct NewJob {
    pub id: Uuid,
    pub name: String,
    /// The name of its status.
    pub context: String,
    pub labels: Vec<String>,
    /// What its runner gets, without the token and secrets.
    pub payload: Value,
    pub matrix: Option<Value>,
    pub strategy: Value,
    pub continue_on_error: bool,
    pub timeout_minutes: i32,
    pub concurrency_group: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: RunId,
    pub repo_id: RepoId,
    pub number: i32,
    pub workflow_path: String,
    pub workflow_name: String,
    pub workflow_blob_oid: String,
    pub commit_oid: String,
    pub ref_name: Vec<u8>,
    pub event: String,
    pub actor_id: Option<UserId>,
    pub trust: String,
    pub contexts: Value,
    pub state: String,
    pub error: Option<String>,
    pub cancel_requested_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// How far a job of the file is.
#[derive(Debug, Clone)]
pub struct FileJob {
    pub key: String,
    /// Missing until all its combinations have finished.
    pub outcome: Option<String>,
    pub outputs: Value,
}

/// Creates a run with the repository's next number and the jobs of its
/// file. Returns its ID and number, or `None` if the trigger has already
/// started this file.
pub async fn insert(
    tx: &mut sqlx::PgConnection,
    run: &NewRun<'_>,
    jobs: &[NewFileJob<'_>],
) -> Result<Option<(RunId, i32)>, DbError> {
    let id = RunId::new();
    let created = sqlx::query!(
        r#"WITH next AS (
             UPDATE repositories SET next_run_number = next_run_number + 1
             WHERE id = $2 AND NOT EXISTS (
                 SELECT 1 FROM workflow_runs
                 WHERE repo_id = $2 AND trigger_key = $3 AND workflow_path = $4)
             RETURNING next_run_number - 1 AS number)
         INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, actor_id, mr_id, revision, trust, contexts,
             state, error, finished_at)
         SELECT $1, $2, number, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
             CASE WHEN $15 = 'error' THEN now() END
         FROM next
         ON CONFLICT (repo_id, trigger_key, workflow_path) DO NOTHING
         RETURNING number"#,
        id.as_uuid(),
        run.repo_id.as_uuid(),
        run.trigger_key,
        run.workflow_path,
        run.workflow_name,
        run.workflow_blob_oid,
        run.commit_oid,
        run.ref_name,
        run.event,
        run.actor_id.as_ref().map(UserId::as_uuid),
        run.mr.map(|(id, _)| id),
        run.mr.map(|(_, revision)| revision),
        run.trust,
        run.contexts,
        run.state,
        run.error
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(created) = created else {
        return Ok(None);
    };
    sqlx::query!(
        "INSERT INTO workflow_jobs (run_id, key, position, needs)
         SELECT $1, j.value->>'key', j.position::int - 1,
             ARRAY(SELECT jsonb_array_elements_text(j.value->'needs'))
         FROM jsonb_array_elements($2::jsonb) WITH ORDINALITY AS j (value, position)",
        id.as_uuid(),
        json(jobs)?
    )
    .execute(&mut *tx)
    .await?;
    Ok(Some((id, created.number)))
}

/// The run, which nobody else can change until the transaction ends.
pub async fn lock(tx: &mut sqlx::PgConnection, run: RunId) -> Result<Option<Run>, DbError> {
    let row = sqlx::query!(
        "SELECT id, repo_id, number, workflow_path, workflow_name, workflow_blob_oid, commit_oid,
             ref, event, actor_id, trust, contexts, state, error, cancel_requested_at, created_at
         FROM workflow_runs WHERE id = $1 FOR UPDATE",
        run.as_uuid()
    )
    .fetch_optional(tx)
    .await?;
    Ok(row.map(|r| Run {
        id: RunId::from_uuid(r.id),
        repo_id: RepoId::from_uuid(r.repo_id),
        number: r.number,
        workflow_path: r.workflow_path,
        workflow_name: r.workflow_name,
        workflow_blob_oid: r.workflow_blob_oid,
        commit_oid: r.commit_oid,
        ref_name: r.r#ref,
        event: r.event,
        actor_id: r.actor_id.map(UserId::from_uuid),
        trust: r.trust,
        contexts: r.contexts,
        state: r.state,
        error: r.error,
        cancel_requested_at: r.cancel_requested_at,
        created_at: r.created_at,
    }))
}

/// The jobs of the run's file, in its order.
pub async fn file_jobs(exec: impl PgExecutor<'_>, run: RunId) -> Result<Vec<FileJob>, DbError> {
    Ok(sqlx::query_as!(
        FileJob,
        "SELECT key, outcome, outputs FROM workflow_jobs WHERE run_id = $1 ORDER BY position",
        run.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// Queues what a job of the file has become: one job, or one for each
/// combination of its matrix.
pub async fn queue(
    tx: &mut sqlx::PgConnection,
    run: RunId,
    key: &str,
    (fail_fast, max_parallel): (bool, Option<i32>),
    jobs: &[NewJob],
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE workflow_jobs SET fail_fast = $3, max_parallel = $4 WHERE run_id = $1 AND key = $2",
        run.as_uuid(),
        key,
        fail_fast,
        max_parallel
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels,
             payload, matrix, strategy, continue_on_error, timeout_minutes, concurrency_group)
         SELECT (j.value->>'id')::uuid, r.id, $2, r.repo_id, r.trust, j.position::int - 1,
             j.value->>'name', j.value->>'context',
             ARRAY(SELECT jsonb_array_elements_text(j.value->'labels')),
             j.value->'payload', nullif(j.value->'matrix', 'null'), j.value->'strategy',
             (j.value->>'continue_on_error')::bool, (j.value->>'timeout_minutes')::int,
             j.value->>'concurrency_group'
         FROM workflow_runs r,
             jsonb_array_elements($3::jsonb) WITH ORDINALITY AS j (value, position)
         WHERE r.id = $1",
        run.as_uuid(),
        key,
        json(jobs)?
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records how a job of the file ended, and for one that couldn't be
/// planned why. The first outcome stays.
pub async fn finish_file_job(
    exec: impl PgExecutor<'_>,
    run: RunId,
    key: &str,
    outcome: &str,
    outputs: &Value,
    error: Option<&str>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_jobs SET outcome = $3, outputs = $4, error = $5
         WHERE run_id = $1 AND key = $2 AND outcome IS NULL",
        run.as_uuid(),
        key,
        outcome,
        outputs,
        error
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Ends a run. The first end stays.
pub async fn finish(exec: impl PgExecutor<'_>, run: RunId, state: &str) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_runs SET state = $2, finished_at = now()
         WHERE id = $1 AND finished_at IS NULL",
        run.as_uuid(),
        state
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Whether what the repository's bots push runs like what people push.
pub async fn trusts_bots(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<bool, DbError> {
    let trusts = sqlx::query_scalar!(
        "SELECT trust_bot_runs FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(trusts.unwrap_or(false))
}

fn json(rows: &(impl Serialize + ?Sized)) -> Result<Value, DbError> {
    serde_json::to_value(rows).map_err(|e| sqlx::Error::Encode(e.into()).into())
}
