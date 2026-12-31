// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs, the jobs of their workflow files, and the jobs that runners get
//! for them. What starts and when is decided by the caller, who holds the
//! run's lock ([`lock`]) while changing how far it is.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use slath_core::ids::{MergeRequestId, RepoId, RunId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;
use crate::ci_approvals::Approval;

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
    /// When that happened, for example the push.
    pub triggered_at: OffsetDateTime,
    pub actor_id: Option<UserId>,
    /// The merge request and its revision.
    pub mr: Option<(Uuid, i32)>,
    /// On whose word it's trusted, or `None` if it's external.
    pub vouched_by: Option<&'a [UserId]>,
    /// Of its commit, if it's external.
    pub approval: Option<Approval>,
    /// Whose code it has, if it's external and runs without an approval, but
    /// only on runners for one job.
    pub isolated_for: Option<&'a [UserId]>,
    /// The secrets that it names and doesn't get, if that's why it needs an
    /// approval.
    pub withheld_secrets: &'a [String],
    /// What expressions can read. Never secrets.
    pub contexts: &'a Value,
    /// How many test files the merge request adds or changes, if the
    /// workflow asks for them.
    pub changed_tests: Option<i32>,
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
    /// Which combination of the matrix, from 0.
    pub position: i32,
    pub name: String,
    /// The name of its status.
    pub context: String,
    pub labels: Vec<String>,
    /// What its runner gets, without the token and secrets.
    pub payload: Value,
    pub step_names: Vec<String>,
    pub matrix: Option<Value>,
    pub strategy: Value,
    pub continue_on_error: bool,
    pub timeout_minutes: i32,
    /// With one, it waits until it's given its turn.
    pub concurrency_group: Option<String>,
    pub cancel_in_progress: bool,
    /// What its token may do, as scopes of access tokens.
    pub token_scopes: Vec<String>,
    /// Whether it wants to prove to other services what it is.
    pub wants_identity: bool,
    /// Whether it names an image or services.
    pub needs_containers: bool,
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
    /// The merge request and its revision.
    pub mr: Option<(Uuid, i32)>,
    pub trust: String,
    pub contexts: Value,
    /// Missing if the workflow doesn't ask for them.
    pub changed_tests: Option<i32>,
    /// The run with the change, if this is one without it.
    pub without_change_of: Option<RunId>,
    /// Missing until the run has arrived in its group.
    pub concurrency_group: Option<String>,
    pub state: String,
    pub error: Option<String>,
    pub cancel_requested_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    /// The newest one.
    pub attempt: i32,
}

/// How far a job of the file is.
#[derive(Debug, Clone)]
pub struct FileJob {
    pub key: String,
    /// Missing until all its combinations have finished.
    pub outcome: Option<String>,
    pub outputs: Value,
    /// The name under which it reported that it couldn't be planned.
    pub context: Option<String>,
    /// The attempt that decides about it.
    pub run_attempt: i32,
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
    let approved_by = run.approval.and_then(|approval| approval.by);
    let trust = if run.vouched_by.is_some() {
        "trusted"
    } else {
        "external"
    };
    let ids = |people: &[UserId]| people.iter().map(|id| *id.as_uuid()).collect();
    let vouched_by: Option<Vec<Uuid>> = run.vouched_by.map(ids);
    let isolated_for: Option<Vec<Uuid>> = run.isolated_for.map(ids);
    let created = sqlx::query!(
        r#"WITH next AS (
             UPDATE repositories SET next_run_number = next_run_number + 1
             WHERE id = $2 AND NOT EXISTS (
                 SELECT 1 FROM workflow_runs
                 WHERE repo_id = $2 AND trigger_key = $3 AND workflow_path = $4)
             RETURNING next_run_number - 1 AS number)
         INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, actor_id, mr_id, revision, trust, contexts,
             state, error, triggered_at, approved_by, approved_at, finished_at, vouched_by,
             isolated_for, withheld_secrets, changed_tests)
         SELECT $1, $2, number, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
             $17, $18, CASE WHEN $19 THEN now() END, CASE WHEN $15 = 'error' THEN now() END, $20,
             $21, $22, $23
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
        trust,
        run.contexts,
        run.state,
        run.error,
        run.triggered_at,
        approved_by.as_ref().map(UserId::as_uuid),
        run.approval.is_some(),
        vouched_by.as_deref() as Option<&[Uuid]>,
        isolated_for.as_deref() as Option<&[Uuid]>,
        run.withheld_secrets,
        run.changed_tests
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(created) = created else {
        return Ok(None);
    };
    insert_file_jobs(&mut *tx, id, jobs).await?;
    if let Some(actor) = run.actor_id {
        note_order(tx, id, actor).await?;
    }
    Ok(Some((id, created.number)))
}

/// Writes down the jobs that the file of a new run has.
pub(crate) async fn insert_file_jobs(
    exec: impl PgExecutor<'_>,
    run: RunId,
    jobs: &[NewFileJob<'_>],
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO workflow_jobs (run_id, key, position, needs)
         SELECT $1, j.value->>'key', j.position::int - 1,
             ARRAY(SELECT jsonb_array_elements_text(j.value->'needs'))
         FROM jsonb_array_elements($2::jsonb) WITH ORDINALITY AS j (value, position)",
        run.as_uuid(),
        json(jobs)?
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Notes for which work order CI works in this attempt of a run: that of the
/// bot who started it, if it's on a branch of the order.
pub(crate) async fn note_order(
    exec: impl PgExecutor<'_>,
    run: RunId,
    actor: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE workflow_runs r SET work_order_id = o.id FROM work_orders o
         WHERE r.id = $1 AND o.repo_id = r.repo_id AND o.bot_id = $2
           AND starts_with(encode(coalesce((SELECT source_ref FROM merge_requests
                   WHERE id = r.mr_id AND source_repo_id = r.repo_id), r.ref), 'escape'),
               'refs/heads/wo/' || o.number || '/')",
        run.as_uuid(),
        actor.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// What has to be known about a run before it can be locked.
#[derive(Debug, Clone)]
pub struct Open {
    pub repo_id: RepoId,
    pub workflow_blob_oid: String,
    pub concurrency_group: Option<String>,
    pub commit_oid: String,
    pub mr: Option<MergeRequestId>,
    pub is_external: bool,
    /// Then it has only some of the file's jobs.
    pub is_without_change: bool,
}

/// A run that hasn't ended, also if it waits for approval.
pub async fn open(exec: impl PgExecutor<'_>, run: RunId) -> Result<Option<Open>, DbError> {
    let row = sqlx::query!(
        r#"SELECT repo_id, workflow_blob_oid, concurrency_group, commit_oid, mr_id,
             trust = 'external' AS "is_external!",
             without_change_of IS NOT NULL AS "is_without_change!" FROM workflow_runs
         WHERE id = $1 AND finished_at IS NULL"#,
        run.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| Open {
        repo_id: RepoId::from_uuid(r.repo_id),
        workflow_blob_oid: r.workflow_blob_oid,
        concurrency_group: r.concurrency_group,
        commit_oid: r.commit_oid,
        mr: r.mr_id.map(MergeRequestId::from_uuid),
        is_external: r.is_external,
        is_without_change: r.is_without_change,
    }))
}

/// The run, which nobody else can change until the transaction ends.
pub async fn lock(tx: &mut sqlx::PgConnection, run: RunId) -> Result<Option<Run>, DbError> {
    let row = sqlx::query!(
        "SELECT id, repo_id, number, workflow_path, workflow_name, workflow_blob_oid, commit_oid,
             ref, event, actor_id, mr_id, revision, trust, contexts, changed_tests,
             without_change_of, concurrency_group, state, error, cancel_requested_at, created_at,
             attempt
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
        mr: r.mr_id.zip(r.revision),
        trust: r.trust,
        contexts: r.contexts,
        changed_tests: r.changed_tests,
        without_change_of: r.without_change_of.map(RunId::from_uuid),
        concurrency_group: r.concurrency_group,
        state: r.state,
        error: r.error,
        cancel_requested_at: r.cancel_requested_at,
        created_at: r.created_at,
        attempt: r.attempt,
    }))
}

/// The jobs of the run's file, in its order.
pub async fn file_jobs(exec: impl PgExecutor<'_>, run: RunId) -> Result<Vec<FileJob>, DbError> {
    Ok(sqlx::query_as!(
        FileJob,
        "SELECT key, outcome, outputs, context, run_attempt FROM workflow_jobs
         WHERE run_id = $1 AND replaced_in IS NULL ORDER BY position",
        run.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// A job for a runner, as far as the others of the run depend on it.
#[derive(Debug, Clone)]
pub struct RunnerJob {
    pub key: String,
    pub name: String,
    pub context: String,
    pub state: String,
    pub is_finished: bool,
    pub continue_on_error: bool,
    pub outputs: Value,
    pub message: Option<String>,
    pub position: i32,
    pub matrix: Option<Value>,
    /// The attempt that ran it, which can be an earlier one.
    pub run_attempt: i32,
}

/// The run's jobs for runners, in the order in which they ended.
pub async fn runner_jobs(exec: impl PgExecutor<'_>, run: RunId) -> Result<Vec<RunnerJob>, DbError> {
    Ok(sqlx::query_as!(
        RunnerJob,
        r#"SELECT key, name, context, state, finished_at IS NOT NULL AS "is_finished!",
             continue_on_error, outputs, message, position, matrix, run_attempt
         FROM ci_jobs WHERE run_id = $1 AND replaced_in IS NULL
         ORDER BY finished_at, position"#,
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
        "UPDATE workflow_jobs SET fail_fast = $3, max_parallel = $4
         WHERE run_id = $1 AND key = $2 AND replaced_in IS NULL",
        run.as_uuid(),
        key,
        fail_fast,
        max_parallel
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels,
             payload, matrix, strategy, continue_on_error, timeout_minutes, concurrency_group,
             cancel_in_progress, token_scopes, step_names, state, run_attempt,
             is_isolated, work_order_id, wants_identity, needs_containers)
         SELECT (j.value->>'id')::uuid, r.id, $2, r.repo_id, r.trust, (j.value->>'position')::int,
             j.value->>'name', j.value->>'context',
             ARRAY(SELECT jsonb_array_elements_text(j.value->'labels')),
             j.value->'payload', nullif(j.value->'matrix', 'null'), j.value->'strategy',
             (j.value->>'continue_on_error')::bool, (j.value->>'timeout_minutes')::int,
             j.value->>'concurrency_group', (j.value->>'cancel_in_progress')::bool,
             ARRAY(SELECT jsonb_array_elements_text(j.value->'token_scopes')),
             ARRAY(SELECT jsonb_array_elements_text(j.value->'step_names')),
             CASE WHEN j.value->>'concurrency_group' IS NULL THEN 'queued' ELSE 'waiting' END,
             r.attempt, r.isolated_for IS NOT NULL, r.work_order_id,
             (j.value->>'wants_identity')::bool, (j.value->>'needs_containers')::bool
         FROM workflow_runs r,
             jsonb_array_elements($3::jsonb) AS j (value)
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
/// planned the name under which it reports that, and why. The first outcome
/// stays.
pub async fn finish_file_job(
    exec: impl PgExecutor<'_>,
    run: RunId,
    key: &str,
    outcome: &str,
    outputs: &Value,
    error: Option<(&str, &str)>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_jobs SET outcome = $3, outputs = $4, context = $5, error = $6
         WHERE run_id = $1 AND key = $2 AND outcome IS NULL",
        run.as_uuid(),
        key,
        outcome,
        outputs,
        error.map(|(context, _)| context),
        error.map(|(_, why)| why)
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Another run of a group that waits or runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRun {
    pub id: RunId,
    pub state: String,
    /// Whether what started it happened later.
    pub is_newer: bool,
}

/// Holds a concurrency group until the transaction ends. Whoever needs it
/// takes it before locking any run, so that two never wait for each other.
pub async fn lock_group(
    tx: &mut sqlx::PgConnection,
    repo: RepoId,
    group: &str,
) -> Result<(), DbError> {
    sqlx::query_scalar!(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci-group:' || $1::uuid::text || $2, 0))",
        repo.as_uuid(),
        group
    )
    .fetch_one(tx)
    .await?;
    Ok(())
}

/// The other runs of a group that haven't finished: at most one that runs
/// and one that waits. The caller holds the group. Trusted and external
/// runs never share one, or foreign code could cancel a deployment by
/// naming its group.
pub async fn others_in_group(
    exec: impl PgExecutor<'_>,
    run: RunId,
    group: &str,
) -> Result<Vec<GroupRun>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT o.id, o.state,
             (o.triggered_at, o.number) > (r.triggered_at, r.number) AS "is_newer!"
         FROM workflow_runs r
         JOIN workflow_runs o ON o.repo_id = r.repo_id AND o.trust = r.trust AND o.id <> r.id
         WHERE r.id = $1 AND o.concurrency_group = $2 AND o.finished_at IS NULL"#,
        run.as_uuid(),
        group
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| GroupRun {
            id: RunId::from_uuid(r.id),
            state: r.state,
            is_newer: r.is_newer,
        })
        .collect())
}

/// Puts a run that waits into its group.
pub async fn join_group(exec: impl PgExecutor<'_>, run: RunId, group: &str) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE workflow_runs SET concurrency_group = $2 WHERE id = $1",
        run.as_uuid(),
        group
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Lets a run that waited run.
pub async fn start(exec: impl PgExecutor<'_>, run: RunId) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_runs SET state = 'running', started_at = now()
         WHERE id = $1 AND state = 'waiting'",
        run.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The runs of an event on a commit that haven't ended, with their groups.
pub async fn unfinished_of(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
    event: &str,
) -> Result<Vec<(RunId, Option<String>)>, DbError> {
    let runs = sqlx::query!(
        "SELECT id, concurrency_group FROM workflow_runs
         WHERE repo_id = $1 AND commit_oid = $2 AND event = $3 AND finished_at IS NULL
         ORDER BY id",
        repo.as_uuid(),
        commit,
        event
    )
    .fetch_all(exec)
    .await?;
    let runs = runs.into_iter();
    Ok(runs
        .map(|run| (RunId::from_uuid(run.id), run.concurrency_group))
        .collect())
}

/// Asks a run to stop: what no runner has yet is cancelled at once. The
/// run itself ends when the jobs that run have ended.
pub async fn request_cancel(
    tx: &mut sqlx::PgConnection,
    run: RunId,
    by: Option<UserId>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_runs SET cancel_requested_at = now(), cancel_requested_by = $2
         WHERE id = $1 AND finished_at IS NULL AND cancel_requested_at IS NULL",
        run.as_uuid(),
        by.as_ref().map(UserId::as_uuid)
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ci_jobs SET state = 'cancelled', finished_at = now()
         WHERE run_id = $1 AND state IN ('waiting', 'queued')",
        run.as_uuid()
    )
    .execute(&mut *tx)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Stops the other combinations of a matrix that is set to fail fast, once
/// one has failed that mustn't: at once if no runner has them yet.
pub async fn stop_failed_matrices(exec: impl PgExecutor<'_>, run: RunId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs c SET cancel_requested_at = now(),
             state = CASE c.state WHEN 'running' THEN c.state ELSE 'cancelled' END,
             finished_at = CASE c.state WHEN 'running' THEN NULL ELSE now() END
         FROM workflow_jobs j
         WHERE j.run_id = $1 AND j.fail_fast AND j.outcome IS NULL
           AND c.run_id = j.run_id AND c.key = j.key AND c.run_attempt = j.run_attempt
           AND c.finished_at IS NULL AND c.cancel_requested_at IS NULL
           AND EXISTS (
               SELECT 1 FROM ci_jobs f
               WHERE f.run_id = j.run_id AND f.key = j.key AND f.run_attempt = j.run_attempt
                 AND f.state IN ('failure', 'error') AND NOT f.continue_on_error)",
        run.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Up to `most` runs, the oldest first, that have been open since `before`
/// and that nothing will take any further: none of their jobs is left for a
/// runner, or they or a job of theirs wait for a group that is free.
pub async fn stuck(
    exec: impl PgExecutor<'_>,
    before: OffsetDateTime,
    most: i64,
) -> Result<Vec<RunId>, DbError> {
    let ids = sqlx::query_scalar!(
        "SELECT r.id FROM workflow_runs r
         WHERE r.finished_at IS NULL AND COALESCE(r.attempt_at, r.created_at) < $1 AND CASE r.state
             WHEN 'running' THEN NOT EXISTS (
                 SELECT 1 FROM ci_jobs c WHERE c.run_id = r.id AND (
                     c.state IN ('queued', 'running') OR c.state = 'waiting' AND EXISTS (
                         SELECT 1 FROM ci_jobs o
                         WHERE o.repo_id = c.repo_id AND o.trust = c.trust
                           AND o.concurrency_group = c.concurrency_group
                           AND o.finished_at IS NULL AND o.state <> 'waiting')))
             WHEN 'waiting' THEN NOT EXISTS (
                 SELECT 1 FROM workflow_runs o
                 WHERE o.repo_id = r.repo_id AND o.trust = r.trust AND o.state = 'running'
                   AND o.concurrency_group = r.concurrency_group AND o.finished_at IS NULL)
             ELSE false END
         ORDER BY r.created_at LIMIT $2",
        before,
        most
    )
    .fetch_all(exec)
    .await?;
    Ok(ids.into_iter().map(RunId::from_uuid).collect())
}

/// The run that waits for a group, if there is one.
pub async fn waiting_in_group(
    exec: impl PgExecutor<'_>,
    (repo, trust): (RepoId, &str),
    group: &str,
) -> Result<Option<RunId>, DbError> {
    let waiting = sqlx::query_scalar!(
        "SELECT id FROM workflow_runs WHERE repo_id = $1 AND trust = $2
             AND concurrency_group = $3 AND state = 'waiting' AND finished_at IS NULL",
        repo.as_uuid(),
        trust,
        group
    );
    Ok(waiting.fetch_optional(exec).await?.map(RunId::from_uuid))
}

/// Ends a run, for the state `error` with the reason. Jobs of its file that
/// never got their turn are cancelled. The first end stays.
pub async fn finish(
    tx: &mut sqlx::PgConnection,
    run: RunId,
    state: &str,
    error: Option<&str>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE workflow_runs SET state = $2, error = $3, finished_at = now()
         WHERE id = $1 AND finished_at IS NULL",
        run.as_uuid(),
        state,
        error
    )
    .execute(&mut *tx)
    .await?;
    let has_ended = done.rows_affected() > 0;
    if has_ended {
        sqlx::query!(
            "UPDATE workflow_jobs SET outcome = 'cancelled' WHERE run_id = $1 AND outcome IS NULL",
            run.as_uuid()
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(has_ended)
}

/// A run as lists show it.
#[derive(Debug, Clone)]
pub struct RunInfo {
    pub id: RunId,
    pub repo_id: RepoId,
    pub number: i32,
    pub workflow_path: String,
    pub workflow_name: String,
    pub commit_oid: String,
    pub ref_name: Vec<u8>,
    pub event: String,
    /// Missing if nobody did, or if the account was deleted.
    pub actor: Option<String>,
    pub trust: String,
    pub approved_at: Option<OffsetDateTime>,
    /// Missing also if a setting did, or if the account was deleted.
    pub approved_by: Option<String>,
    /// It runs without an approval, but only on runners for one job.
    pub is_isolated: bool,
    /// The secrets that it names and doesn't get, if that's why it needs an
    /// approval. `*` is one whose name it computes.
    pub withheld_secrets: Vec<String>,
    /// It runs the tests of a merge request on the code before its change,
    pub is_without_change: bool,
    /// and this is the number of the run with it.
    pub with_change: Option<i32>,
    /// The number of the newest run without the change, if this is one with
    /// it.
    pub without_change: Option<i32>,
    pub concurrency_group: Option<String>,
    pub state: String,
    /// The newest one.
    pub attempt: i32,
    pub error: Option<String>,
    pub cancel_requested_at: Option<OffsetDateTime>,
    /// Missing also if a newer run did.
    pub cancel_requested_by: Option<String>,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
}

/// Which runs a list has; everything that's given must hold.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunFilter<'a> {
    pub number: Option<i32>,
    pub commit_oid: Option<&'a str>,
    /// Full name of the branch or tag.
    pub ref_name: Option<&'a [u8]>,
    pub state: Option<&'a str>,
    pub is_over: Option<bool>,
}

/// Runs with the names of the people. Lists differ in what comes after the
/// tables, which is `$rest`.
macro_rules! run_infos {
    ($exec:expr, $rest:tt, $($given:expr),* $(,)?) => {{
        let rows = sqlx::query!(
            r#"SELECT r.id, r.repo_id, r.number, r.workflow_path, r.workflow_name, r.commit_oid,
                 r.ref, r.event, an.name::text AS actor, r.trust, r.approved_at,
                 bn.name::text AS approved_by, r.concurrency_group, r.state, r.attempt, r.error,
                 r.cancel_requested_at, cn.name::text AS cancel_requested_by, r.created_at,
                 r.started_at, r.finished_at, r.isolated_for IS NOT NULL AS "is_isolated!",
                 r.withheld_secrets, r.without_change_of IS NOT NULL AS "is_without_change!",
                 (SELECT o.number FROM workflow_runs o WHERE o.id = r.without_change_of)
                     AS with_change,
                 (SELECT max(o.number) FROM workflow_runs o WHERE o.without_change_of = r.id)
                     AS without_change
             FROM workflow_runs r
             LEFT JOIN users a ON a.id = r.actor_id AND a.state <> 'deleted'
             LEFT JOIN namespaces an ON an.id = a.namespace_id
             LEFT JOIN users b ON b.id = r.approved_by AND b.state <> 'deleted'
             LEFT JOIN namespaces bn ON bn.id = b.namespace_id
             LEFT JOIN users c ON c.id = r.cancel_requested_by AND c.state <> 'deleted'
             LEFT JOIN namespaces cn ON cn.id = c.namespace_id "# + $rest,
            $($given),*
        )
        .fetch_all($exec)
        .await?;
        rows.into_iter()
            .map(|r| $crate::ci_runs::RunInfo {
                id: slath_core::ids::RunId::from_uuid(r.id),
                repo_id: slath_core::ids::RepoId::from_uuid(r.repo_id),
                number: r.number,
                workflow_path: r.workflow_path,
                workflow_name: r.workflow_name,
                commit_oid: r.commit_oid,
                ref_name: r.r#ref,
                event: r.event,
                actor: r.actor,
                trust: r.trust,
                approved_at: r.approved_at,
                approved_by: r.approved_by,
                is_isolated: r.is_isolated,
                withheld_secrets: r.withheld_secrets,
                is_without_change: r.is_without_change,
                with_change: r.with_change,
                without_change: r.without_change,
                concurrency_group: r.concurrency_group,
                state: r.state,
                attempt: r.attempt,
                error: r.error,
                cancel_requested_at: r.cancel_requested_at,
                cancel_requested_by: r.cancel_requested_by,
                created_at: r.created_at,
                started_at: r.started_at,
                finished_at: r.finished_at,
            })
            .collect::<Vec<_>>()
    }};
}
pub(crate) use run_infos;

/// A repository's runs, newest first.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    filter: RunFilter<'_>,
    (offset, limit): (i64, i64),
) -> Result<Vec<RunInfo>, DbError> {
    Ok(run_infos!(
        exec,
        "WHERE r.repo_id = $1 AND ($2::int IS NULL OR r.number = $2)
             AND ($3::text IS NULL OR r.commit_oid = $3) AND ($4::bytea IS NULL OR r.ref = $4)
             AND ($5::text IS NULL OR r.state = $5)
             AND ($6::bool IS NULL OR (r.finished_at IS NOT NULL) = $6)
         ORDER BY r.number DESC OFFSET $7 LIMIT $8",
        repo.as_uuid(),
        filter.number,
        filter.commit_oid,
        filter.ref_name,
        filter.state,
        filter.is_over,
        offset,
        limit,
    ))
}

/// What a run that was started by hand has been given, as text.
pub async fn inputs(
    exec: impl PgExecutor<'_>,
    run: RunId,
) -> Result<BTreeMap<String, String>, DbError> {
    let given = sqlx::query_scalar!(
        "SELECT contexts->'github'->'event'->'inputs' FROM workflow_runs WHERE id = $1",
        run.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    let given = given.flatten().unwrap_or_default();
    Ok(serde_json::from_value(given).unwrap_or_default())
}

/// Removes runs whose newest attempt ended more than `days` ago or has waited
/// for approval for so long, at most `limit`. Returns them with their repositories.
pub async fn purge(
    exec: impl PgExecutor<'_>,
    days: i32,
    limit: usize,
) -> Result<Vec<(RepoId, RunId)>, DbError> {
    let gone = sqlx::query!(
        "WITH old AS (
             SELECT id FROM workflow_runs
             WHERE finished_at < now() - make_interval(days => $1)
                OR (finished_at IS NULL AND state = 'awaiting_approval'
                    AND COALESCE(attempt_at, created_at) < now() - make_interval(days => $1))
             LIMIT $2 FOR UPDATE SKIP LOCKED
         ), kept AS (
             UPDATE work_orders o SET past_ci_seconds = past_ci_seconds + used.seconds
             FROM (
                 SELECT work_order_id,
                     ceil(extract(epoch FROM sum(finished_at - started_at)))::bigint AS seconds
                 FROM ci_jobs WHERE run_id IN (SELECT id FROM old) AND work_order_id IS NOT NULL
                     AND started_at IS NOT NULL AND finished_at IS NOT NULL
                 GROUP BY work_order_id
             ) used WHERE o.id = used.work_order_id
         )
         DELETE FROM workflow_runs WHERE id IN (SELECT id FROM old) RETURNING repo_id, id",
        days,
        i64::try_from(limit).unwrap_or(i64::MAX)
    )
    .fetch_all(exec)
    .await?;
    let ids = gone.into_iter();
    Ok(ids
        .map(|run| (RepoId::from_uuid(run.repo_id), RunId::from_uuid(run.id)))
        .collect())
}

/// Remembers that a repository has workflow files.
pub async fn note_workflows(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE repositories SET has_workflows = true WHERE id = $1 AND NOT has_workflows",
        repo.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Whether a repository ever had a run or a workflow.
pub async fn had_any(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT next_run_number > 1 OR has_workflows AS "had_any!" FROM repositories WHERE id = $1"#,
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .unwrap_or(false))
}

/// Which of the runs there are.
pub async fn existing(exec: impl PgExecutor<'_>, runs: &[RunId]) -> Result<Vec<RunId>, DbError> {
    let runs: Vec<Uuid> = runs.iter().map(|run| *run.as_uuid()).collect();
    let known = sqlx::query_scalar!("SELECT id FROM workflow_runs WHERE id = ANY($1)", &runs)
        .fetch_all(exec)
        .await?;
    Ok(known.into_iter().map(RunId::from_uuid).collect())
}

/// A job of a run's file, in its order.
#[derive(Debug, Clone)]
pub struct JobInfo {
    pub key: String,
    pub needs: Vec<String>,
    pub outcome: Option<String>,
    /// Why it couldn't be planned.
    pub error: Option<String>,
}

/// The jobs of a run's file, as they were in one of its attempts.
pub async fn job_infos(
    exec: impl PgExecutor<'_>,
    run: RunId,
    attempt: i32,
) -> Result<Vec<JobInfo>, DbError> {
    Ok(sqlx::query_as!(
        JobInfo,
        "SELECT key, needs, outcome, error FROM workflow_jobs
         WHERE run_id = $1 AND run_attempt <= $2 AND (replaced_in IS NULL OR replaced_in > $2)
         ORDER BY position",
        run.as_uuid(),
        attempt
    )
    .fetch_all(exec)
    .await?)
}

/// What a job for a runner is called in addresses: the key of its job in
/// the file, and with a matrix also the number of the combination, such as
/// `test.2`. Keys have no dots.
pub fn job_id((key, position): (&str, i32), has_matrix: bool) -> String {
    if has_matrix {
        format!("{key}.{}", position.saturating_add(1))
    } else {
        key.to_owned()
    }
}

/// What a job of the file has become: a job for a runner.
#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub key: String,
    /// Which combination of the matrix, if there's one.
    pub position: i32,
    pub has_matrix: bool,
    /// The values of its combination as JSON, always written the same way.
    pub matrix: Option<String>,
    pub name: String,
    /// The name of its status.
    pub context: String,
    pub labels: Vec<String>,
    pub state: String,
    /// Why it ended as it did, if no step says it.
    pub message: Option<String>,
    /// It waits, since the machines for it take no code from outside.
    pub needs_trust: bool,
    pub step_names: Vec<String>,
    /// As its runner reports them; empty before.
    pub steps: Value,
    /// Of its log so far, in bytes.
    pub log_size: i64,
    /// The attempt that ran it, which can be an earlier one.
    pub run_attempt: i32,
    pub queued_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
}

/// The jobs for runners of one attempt of a run.
pub async fn task_infos(
    exec: impl PgExecutor<'_>,
    run: RunId,
    attempt: i32,
) -> Result<Vec<TaskInfo>, DbError> {
    Ok(sqlx::query_as!(
        TaskInfo,
        r#"SELECT key, position, matrix IS NOT NULL AS "has_matrix!", matrix::text AS matrix, name,
             context, labels, state, message, step_names, steps, log_size, run_attempt, queued_at,
             started_at, finished_at,
             CASE WHEN state = 'queued' AND trust = 'external' THEN ci_job_needs_trust(id)
                 ELSE false END AS "needs_trust!"
         FROM ci_jobs
         WHERE run_id = $1 AND run_attempt <= $2 AND (replaced_in IS NULL OR replaced_in > $2)
         ORDER BY position"#,
        run.as_uuid(),
        attempt
    )
    .fetch_all(exec)
    .await?)
}

fn json(rows: &(impl Serialize + ?Sized)) -> Result<Value, DbError> {
    serde_json::to_value(rows).map_err(|e| sqlx::Error::Encode(e.into()).into())
}
