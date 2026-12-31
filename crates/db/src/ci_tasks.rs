// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which runner gets which job, and what it reports about it.

use serde_json::Value;
use slath_core::ids::{RepoId, RunId, RunnerId, UserId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;

/// Assignments happen one after the other: each counts the running jobs.
const LOCK: i64 = 0x736c_6174_685f_6369;

/// Notes that a runner asks for work, its version, and where it is.
pub async fn seen(
    exec: impl PgExecutor<'_>,
    runner: RunnerId,
    version: &str,
    is_next_to_server: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE runners SET last_seen_at = now(), version = $2, is_next_to_server = $3
         WHERE id = $1",
        runner.as_uuid(),
        version,
        is_next_to_server
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A job that waits for a runner.
#[derive(Debug, Clone, Copy)]
pub struct NextJob {
    pub id: Uuid,
    pub run_id: RunId,
    pub is_trusted: bool,
    /// It has code of bots, which only gets runners for one job.
    pub is_isolated: bool,
    /// The time that its work order has for CI is used up.
    pub is_over_budget: bool,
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
) -> Result<Option<NextJob>, DbError> {
    let next = sqlx::query!(
        r#"WITH RECURSIVE me AS (
             SELECT repo_id, org_id, labels, is_ephemeral, mode = 'container' AS has_containers,
                 accepts_external AND mode = 'container' AND NOT is_next_to_server AS external
             FROM runners WHERE id = $1 AND NOT is_disabled
               AND (mode = 'container' OR NOT is_next_to_server)
               AND NOT (is_ephemeral AND EXISTS (SELECT 1 FROM ci_jobs WHERE runner_id = $1))
         ), waiting AS (
             (SELECT repo_id FROM ci_jobs WHERE state = 'queued' ORDER BY repo_id LIMIT 1)
             UNION ALL
             SELECT following.repo_id FROM waiting q CROSS JOIN LATERAL (
                 SELECT repo_id FROM ci_jobs WHERE state = 'queued' AND repo_id > q.repo_id
                 ORDER BY repo_id LIMIT 1
             ) following
         )
         SELECT first.id AS "id!", first.run_id AS "run_id!", first.is_trusted AS "is_trusted!",
             first.is_isolated AS "is_isolated!",
             coalesce((SELECT is_used_up FROM work_order_ci WHERE id = first.work_order_id), false)
                 AS "is_over_budget!"
         FROM (
             SELECT q.repo_id, me.labels, me.external, me.is_ephemeral, me.has_containers
             FROM me CROSS JOIN waiting q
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
             SELECT j.id, j.run_id, j.trust = 'trusted' AS is_trusted, j.is_isolated,
                 j.work_order_id
             FROM ci_jobs j
             WHERE j.repo_id = turn.repo_id AND j.state = 'queued'
               AND j.labels <@ turn.labels AND (j.trust = 'trusted' OR turn.external)
               AND (NOT j.is_isolated OR turn.is_ephemeral)
               AND (NOT j.needs_containers OR turn.has_containers)
               AND NOT EXISTS (
                   SELECT 1 FROM workflow_jobs w
                   WHERE w.run_id = j.run_id AND w.key = j.key AND w.run_attempt = j.run_attempt
                     AND w.max_parallel <= (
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
    .await?;
    Ok(next.map(|row| NextJob {
        id: row.id,
        run_id: RunId::from_uuid(row.run_id),
        is_trusted: row.is_trusted,
        is_isolated: row.is_isolated,
        is_over_budget: row.is_over_budget,
    }))
}

/// A run with jobs that have to stop, since the time that a work order has
/// for CI is used up.
#[derive(Debug, Clone, Copy)]
pub struct OverBudget {
    pub run: RunId,
    pub run_number: i32,
    pub order: Uuid,
    pub order_number: i32,
    pub max_minutes: i32,
}

pub async fn over_budget(exec: impl PgExecutor<'_>) -> Result<Vec<OverBudget>, DbError> {
    let runs = sqlx::query!(
        r#"WITH open AS (
             SELECT DISTINCT work_order_id, run_id FROM ci_jobs
             WHERE work_order_id IS NOT NULL AND finished_at IS NULL
               AND cancel_requested_at IS NULL
         ), used_up AS (
             SELECT c.id, c.number, c.max_ci_minutes FROM work_order_ci c
             WHERE c.id IN (SELECT work_order_id FROM open) AND c.is_used_up
         )
         SELECT r.id AS "run!", r.number AS "run_number!", o.id AS "order!",
             o.number AS "order_number!", o.max_ci_minutes AS "max_minutes!"
         FROM open JOIN used_up o ON o.id = open.work_order_id
         JOIN workflow_runs r ON r.id = open.run_id LIMIT 200"#
    );
    let runs = runs.fetch_all(exec).await?.into_iter();
    Ok(runs
        .map(|row| OverBudget {
            run: RunId::from_uuid(row.run),
            run_number: row.run_number,
            order: row.order,
            order_number: row.order_number,
            max_minutes: row.max_minutes,
        })
        .collect())
}

/// Stops the jobs of a run that an order pays for, and says why: at once if
/// no runner has them yet.
pub async fn stop_for_budget(
    exec: impl PgExecutor<'_>,
    run: RunId,
    order: Uuid,
    why: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET message = $3,
             cancel_requested_at = CASE state WHEN 'running' THEN now() END,
             finished_at = CASE state WHEN 'running' THEN NULL ELSE now() END,
             state = CASE state WHEN 'running' THEN state ELSE 'error' END
         WHERE run_id = $1 AND work_order_id = $2 AND finished_at IS NULL
           AND cancel_requested_at IS NULL",
        run.as_uuid(),
        order,
        why
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The repository of a run that needed no approval, and those because of
/// whom: they vouch for it, or it's isolated and has their code.
pub async fn answerable(
    exec: impl PgExecutor<'_>,
    run: RunId,
) -> Result<Option<(RepoId, Vec<UserId>)>, DbError> {
    let row = sqlx::query!(
        r#"SELECT repo_id, coalesce(vouched_by, isolated_for) AS "people!" FROM workflow_runs
           WHERE id = $1 AND (vouched_by IS NOT NULL OR isolated_for IS NOT NULL)"#,
        run.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| {
        let people = r.people.into_iter().map(UserId::from_uuid).collect();
        (RepoId::from_uuid(r.repo_id), people)
    }))
}

/// Ends the jobs of a run that no runner has taken yet, and says why.
pub async fn refuse(exec: impl PgExecutor<'_>, run: RunId, why: &str) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET state = 'error', message = $2, finished_at = now()
         WHERE run_id = $1 AND state = 'queued'",
        run.as_uuid(),
        why
    )
    .execute(exec)
    .await?;
    Ok(())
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
    pub repo_id: RepoId,
    pub run_id: RunId,
    pub run_number: i32,
    pub run_attempt: i32,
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
    pub wants_identity: bool,
    /// Whether only people have had a part in its code, no bots.
    pub is_of_people: bool,
    /// Whether its check says that it can't run without a trusted run.
    pub said_needs_trust: bool,
}

pub async fn assigned(exec: impl PgExecutor<'_>, job: Uuid) -> Result<Assigned, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.repo_id, j.run_id, r.number, j.run_attempt, r.workflow_name, r.contexts, j.key, j.matrix, j.strategy,
             j.payload, j.trust, j.timeout_minutes, j.wants_identity,
             j.reported IS NOT DISTINCT FROM 'needs_trust' AS "said_needs_trust!",
             r.vouched_by IS NOT NULL AND NOT EXISTS (
                 SELECT FROM unnest(r.vouched_by) AS v (id) LEFT JOIN users u ON u.id = v.id
                 WHERE u.kind IS DISTINCT FROM 'human') AS "is_of_people!",
             (SELECT coalesce(jsonb_object_agg(n.key,
                  jsonb_build_object('result', n.outcome, 'outputs', n.outputs)), '{}')
              FROM workflow_jobs n WHERE n.run_id = j.run_id AND n.key = ANY(w.needs)
                AND n.replaced_in IS NULL) AS "needs!"
         FROM ci_jobs j
         JOIN workflow_runs r ON r.id = j.run_id
         JOIN workflow_jobs w ON w.run_id = j.run_id AND w.key = j.key
             AND w.run_attempt = j.run_attempt
         WHERE j.id = $1"#,
        job
    )
    .fetch_one(exec)
    .await?;
    Ok(Assigned {
        repo_id: RepoId::from_uuid(row.repo_id),
        run_id: RunId::from_uuid(row.run_id),
        run_number: row.number,
        run_attempt: row.run_attempt,
        workflow_name: row.workflow_name,
        contexts: row.contexts,
        key: row.key,
        needs: row.needs,
        matrix: row.matrix,
        strategy: row.strategy,
        payload: row.payload,
        trust: row.trust,
        timeout_minutes: row.timeout_minutes,
        wants_identity: row.wants_identity,
        is_of_people: row.is_of_people,
        said_needs_trust: row.said_needs_trust,
    })
}

/// A job as its runner has reported it so far.
#[derive(Debug)]
pub struct Reported {
    pub id: Uuid,
    pub run_id: RunId,
    pub is_finished: bool,
    /// The run is to stop, or just this job.
    pub is_cancelled: bool,
    /// Empty before the first report.
    pub steps: Value,
    pub step_count: i32,
    pub log_rows: i64,
    pub log_size: i64,
}

/// The job behind a task, if it's still this runner's. No other report
/// about it is taken until the transaction ends.
pub async fn lock(
    tx: &mut sqlx::PgConnection,
    task: Uuid,
    runner: RunnerId,
) -> Result<Option<Reported>, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.id, j.run_id, j.finished_at IS NOT NULL AS "is_finished!",
             (j.cancel_requested_at IS NOT NULL OR r.cancel_requested_at IS NOT NULL)
                 AS "is_cancelled!",
             j.steps, jsonb_array_length(j.payload->'steps') AS "step_count!",
             j.log_rows, j.log_size
         FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
         WHERE j.task_id = $1 AND j.runner_id = $2 FOR UPDATE OF j"#,
        task,
        runner.as_uuid()
    )
    .fetch_optional(tx)
    .await?;
    Ok(row.map(|row| Reported {
        id: row.id,
        run_id: RunId::from_uuid(row.run_id),
        is_finished: row.is_finished,
        is_cancelled: row.is_cancelled,
        steps: row.steps,
        step_count: row.step_count,
        log_rows: row.log_rows,
        log_size: row.log_size,
    }))
}

/// Stores how far a job is.
pub async fn store(
    exec: impl PgExecutor<'_>,
    job: Uuid,
    steps: &Value,
    log_rows: i64,
    log_size: i64,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET steps = $2, log_rows = $3, log_size = $4, last_report_at = now()
         WHERE id = $1",
        job,
        steps,
        log_rows,
        log_size
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// How much of a job's log there is.
#[derive(Debug, Clone, Copy)]
pub struct LogSize {
    pub job: Uuid,
    pub has_matrix: bool,
    pub bytes: i64,
    pub rows: i64,
}

/// The log of a job by its place in an attempt of the run: the key of its
/// job in the file and which combination of the matrix it is.
pub async fn log_size(
    exec: impl PgExecutor<'_>,
    (run, attempt): (RunId, i32),
    (key, position): (&str, i32),
) -> Result<Option<LogSize>, DbError> {
    Ok(sqlx::query_as!(
        LogSize,
        r#"SELECT id AS job, matrix IS NOT NULL AS "has_matrix!", log_size AS bytes,
             log_rows AS rows
         FROM ci_jobs WHERE run_id = $1 AND key = $2 AND position = $3
             AND run_attempt <= $4 AND (replaced_in IS NULL OR replaced_in > $4)"#,
        run.as_uuid(),
        key,
        position,
        attempt
    )
    .fetch_optional(exec)
    .await?)
}

/// Ends a job, and with it its token. A runner for a single job is gone
/// then. Without a message, it keeps the one that says why it was stopped.
pub async fn finish(
    tx: &mut sqlx::PgConnection,
    job: Uuid,
    state: &str,
    message: Option<&str>,
    outputs: &Value,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET state = $2, message = coalesce($3, message), outputs = $4,
             token_hash = NULL,
             finished_at = now()
         WHERE id = $1",
        job,
        state,
        message,
        outputs
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM runners r USING ci_jobs j
         WHERE j.id = $1 AND r.id = j.runner_id AND r.is_ephemeral",
        job
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Which jobs their runners lose.
#[derive(Debug, Clone, Copy)]
pub enum Lost {
    /// Those of which nothing was heard for so many seconds, or that are
    /// ten minutes over their time.
    Silent(f64),
    /// Those of a runner that is to be removed.
    Of(RunnerId),
}

/// Takes jobs away from runners. A job of which no
/// step has started goes to another runner, once; others fail. Returns the
/// runs of those that ended, and whether any is waiting for a runner again.
pub async fn lose(tx: &mut sqlx::PgConnection, which: Lost) -> Result<(Vec<RunId>, bool), DbError> {
    let (idle_seconds, runner, why) = match which {
        Lost::Silent(seconds) => (seconds, None, "The runner stopped reporting."),
        Lost::Of(id) => (0.0, Some(*id.as_uuid()), "The runner was removed."),
    };
    let lost = sqlx::query!(
        r#"WITH lost AS (
             SELECT j.id, j.runner_id,
                 j.cancel_requested_at IS NOT NULL OR r.cancel_requested_at IS NOT NULL AS stops,
                 j.attempt < 2
                     AND NOT jsonb_path_exists(j.steps,
                         '$[*] ? (@.type() != "string" || @ != "waiting")') AS is_new
             FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
             WHERE j.state = 'running'
               AND CASE WHEN $2::uuid IS NOT NULL THEN j.runner_id = $2
                 ELSE j.last_report_at < now() - make_interval(secs => $1)
                   OR j.started_at < now() - make_interval(mins => j.timeout_minutes + 10) END
             LIMIT 500 FOR UPDATE OF j SKIP LOCKED
         )
         UPDATE ci_jobs j SET
             state = CASE WHEN stops THEN 'cancelled' WHEN is_new THEN 'queued' ELSE 'error' END,
             finished_at = CASE WHEN is_new AND NOT stops THEN NULL ELSE now() END,
             started_at = CASE WHEN is_new AND NOT stops THEN NULL ELSE j.started_at END,
             message = CASE WHEN is_new AND NOT stops THEN NULL ELSE $3 END,
             steps = CASE WHEN is_new THEN '[]' ELSE j.steps END,
             log_rows = CASE WHEN is_new THEN 0 ELSE j.log_rows END,
             log_size = CASE WHEN is_new THEN 0 ELSE j.log_size END,
             task_id = NULL, token_hash = NULL
         FROM lost WHERE j.id = lost.id
         RETURNING j.run_id, lost.runner_id, j.finished_at IS NOT NULL AS "has_ended!""#,
        idle_seconds,
        runner,
        why
    )
    .fetch_all(&mut *tx)
    .await?;
    let runners: Vec<Uuid> = lost.iter().filter_map(|job| job.runner_id).collect();
    sqlx::query!(
        "DELETE FROM runners WHERE id = ANY($1) AND is_ephemeral",
        &runners
    )
    .execute(tx)
    .await?;
    let ended = lost.iter().filter(|job| job.has_ended);
    let mut runs: Vec<RunId> = ended.map(|job| RunId::from_uuid(job.run_id)).collect();
    runs.sort_unstable();
    runs.dedup();
    Ok((runs, lost.iter().any(|job| !job.has_ended)))
}

/// The job that a token belongs to.
#[derive(Debug)]
pub struct TokenJob {
    pub id: Uuid,
    pub repo_id: RepoId,
    pub is_trusted: bool,
    /// Whether its code comes from another repository.
    pub is_from_fork: bool,
    pub scopes: Vec<String>,
}

/// The running job with this token. Ten minutes after the job's time is up,
/// the token ends, whether or not its runner has said anything.
pub async fn by_token(
    exec: impl PgExecutor<'_>,
    token_hash: &[u8],
) -> Result<Option<TokenJob>, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.id, j.repo_id, j.trust = 'trusted' AS "is_trusted!", j.token_scopes,
             m.id IS NOT NULL AND m.source_repo_id IS DISTINCT FROM j.repo_id AS "is_from_fork!"
         FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
         LEFT JOIN merge_requests m ON m.id = r.mr_id
         WHERE j.token_hash = $1 AND j.state = 'running'
           AND j.started_at > now() - make_interval(mins => j.timeout_minutes + 10)"#,
        token_hash
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|row| TokenJob {
        id: row.id,
        repo_id: RepoId::from_uuid(row.repo_id),
        is_trusted: row.is_trusted,
        is_from_fork: row.is_from_fork,
        scopes: row.token_scopes,
    }))
}

/// The job that a runner works on. Nothing if the task isn't this runner's
/// or has ended.
pub async fn by_task(
    exec: impl PgExecutor<'_>,
    task: Uuid,
    runner: RunnerId,
) -> Result<Option<TokenJob>, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.id, j.repo_id, j.trust = 'trusted' AS "is_trusted!", j.token_scopes,
             m.id IS NOT NULL AND m.source_repo_id IS DISTINCT FROM j.repo_id AS "is_from_fork!"
         FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
         LEFT JOIN merge_requests m ON m.id = r.mr_id
         WHERE j.task_id = $1 AND j.runner_id = $2 AND j.finished_at IS NULL"#,
        task,
        runner.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|row| TokenJob {
        id: row.id,
        repo_id: RepoId::from_uuid(row.repo_id),
        is_trusted: row.is_trusted,
        is_from_fork: row.is_from_fork,
        scopes: row.token_scopes,
    }))
}

/// The commit that a job runs for.
pub async fn commit_of(exec: impl PgExecutor<'_>, job: Uuid) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT r.commit_oid FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id WHERE j.id = $1",
        job
    )
    .fetch_optional(exec)
    .await?)
}
