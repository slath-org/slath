// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Work orders: an issue or a merge request delegated to a bot, and the
//! events that record what was decided under them.

use slath_core::ids::{RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// A work order.
#[derive(Debug, Clone)]
pub struct WorkOrder {
    pub id: uuid::Uuid,
    pub repo_id: RepoId,
    pub number: i32,
    /// `issue` or `merge_request`.
    pub target_kind: String,
    pub issue_id: Option<uuid::Uuid>,
    pub mr_id: Option<uuid::Uuid>,
    pub bot_id: UserId,
    pub creator_id: Option<UserId>,
    pub origin: String,
    pub goal: String,
    pub instructions: Option<String>,
    pub scope: Vec<String>,
    pub max_revisions: i32,
    pub max_open_mrs: i32,
    pub max_ci_minutes: i32,
    pub expires_at: OffsetDateTime,
    pub required_checks: Vec<String>,
    pub reviewer_ids: Vec<uuid::Uuid>,
    /// `all`, `members`, or `writers`.
    pub content_trust: String,
    /// `none`, `optional`, or `required`.
    pub plan: String,
    /// `open` or `ended`.
    pub state: String,
    pub end_reason: Option<String>,
    /// Why a `stopped` order stopped when no person stopped it: `bot` or
    /// `creator`.
    pub end_cause: Option<String>,
    pub ended_by: Option<UserId>,
    pub ended_at: Option<OffsetDateTime>,
    pub claimed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// A new order; the caller has checked every field.
#[derive(Debug, Clone)]
pub struct NewWorkOrder<'a> {
    pub repo_id: RepoId,
    pub target_kind: &'a str,
    pub issue_id: Option<uuid::Uuid>,
    pub mr_id: Option<uuid::Uuid>,
    pub bot_id: UserId,
    pub creator_id: UserId,
    pub origin: &'a str,
    pub goal: &'a str,
    pub instructions: Option<&'a str>,
    pub scope: &'a [String],
    pub max_revisions: i32,
    pub max_open_mrs: i32,
    pub max_ci_minutes: i32,
    pub expires_at: OffsetDateTime,
    pub required_checks: &'a [String],
    pub reviewer_ids: &'a [uuid::Uuid],
    pub content_trust: &'a str,
    pub plan: &'a str,
}

/// One decision under an order.
#[derive(Debug, Clone)]
pub struct Event {
    pub id: uuid::Uuid,
    pub action: String,
    /// `allowed` or `denied`.
    pub decision: String,
    pub policy: Option<String>,
    pub target: Option<String>,
    pub actor_id: Option<UserId>,
    /// What an `instructions.deliver` event delivered; `None` otherwise.
    pub detail: Option<serde_json::Value>,
    pub created_at: OffsetDateTime,
}

macro_rules! order {
    ($r:expr) => {{
        let r = $r;
        WorkOrder {
            id: r.id,
            repo_id: RepoId::from_uuid(r.repo_id),
            number: r.number,
            target_kind: r.target_kind,
            issue_id: r.issue_id,
            mr_id: r.mr_id,
            bot_id: UserId::from_uuid(r.bot_id),
            creator_id: r.creator_id.map(UserId::from_uuid),
            origin: r.origin,
            goal: r.goal,
            instructions: r.instructions,
            scope: r.scope,
            max_revisions: r.max_revisions,
            max_open_mrs: r.max_open_mrs,
            max_ci_minutes: r.max_ci_minutes,
            expires_at: r.expires_at,
            required_checks: r.required_checks,
            reviewer_ids: r.reviewer_ids,
            content_trust: r.content_trust,
            plan: r.plan,
            state: r.state,
            end_reason: r.end_reason,
            end_cause: r.end_cause,
            ended_by: r.ended_by.map(UserId::from_uuid),
            ended_at: r.ended_at,
            claimed_at: r.claimed_at,
            created_at: r.created_at,
        }
    }};
}

/// Inserts an order with the repository's next order number. Fails with a
/// unique violation (`work_orders_open_issue`, `work_orders_open_mr`) if
/// the target has an open order.
pub async fn insert(
    tx: &mut sqlx::PgConnection,
    o: &NewWorkOrder<'_>,
) -> Result<WorkOrder, DbError> {
    let number = sqlx::query_scalar!(
        "UPDATE repositories SET next_work_order_number = next_work_order_number + 1 WHERE id = $1
         RETURNING next_work_order_number - 1 AS \"n!\"",
        o.repo_id.as_uuid()
    )
    .fetch_one(&mut *tx)
    .await?;
    let r = sqlx::query!(
        "INSERT INTO work_orders (id, repo_id, number, target_kind, issue_id, mr_id, bot_id,
             creator_id, origin, goal, instructions, scope, max_revisions, max_open_mrs, expires_at,
             required_checks, reviewer_ids, content_trust, plan, max_ci_minutes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18,
             $19, $20)
         RETURNING *",
        uuid::Uuid::now_v7(),
        o.repo_id.as_uuid(),
        number,
        o.target_kind,
        o.issue_id,
        o.mr_id,
        o.bot_id.as_uuid(),
        o.creator_id.as_uuid(),
        o.origin,
        o.goal,
        o.instructions,
        o.scope,
        o.max_revisions,
        o.max_open_mrs,
        o.expires_at,
        o.required_checks,
        o.reviewer_ids,
        o.content_trust,
        o.plan,
        o.max_ci_minutes
    )
    .fetch_one(&mut *tx)
    .await;
    match r {
        Ok(r) => Ok(order!(r)),
        Err(sqlx::Error::Database(e))
            if matches!(
                e.constraint(),
                Some("work_orders_open_issue" | "work_orders_open_mr")
            ) =>
        {
            Err(DbError::Conflict("target"))
        }
        Err(e) => Err(e.into()),
    }
}

/// An order by its number in a repository.
pub async fn get(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    number: i32,
) -> Result<Option<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE repo_id = $1 AND number = $2",
        repo.as_uuid(),
        number
    )
    .fetch_optional(exec)
    .await?
    .map(|r| order!(r)))
}

/// An order by ID.
pub async fn get_by_id(
    exec: impl PgExecutor<'_>,
    id: uuid::Uuid,
) -> Result<Option<WorkOrder>, DbError> {
    Ok(sqlx::query!("SELECT * FROM work_orders WHERE id = $1", id)
        .fetch_optional(exec)
        .await?
        .map(|r| order!(r)))
}

/// A repository's orders, newest first; with `state`, only those.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    state: Option<&str>,
    offset: i64,
    limit: i64,
) -> Result<Vec<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE repo_id = $1 AND ($2::text IS NULL OR state = $2)
         ORDER BY number DESC OFFSET $3 LIMIT $4",
        repo.as_uuid(),
        state,
        offset,
        limit
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| order!(r))
    .collect())
}

/// A bot's open orders, oldest first; with `repos`, only in those.
pub async fn open_for_bot(
    exec: impl PgExecutor<'_>,
    bot: UserId,
    repos: Option<&[uuid::Uuid]>,
) -> Result<Vec<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE bot_id = $1 AND state = 'open'
           AND ($2::uuid[] IS NULL OR repo_id = ANY($2))
         ORDER BY created_at, id",
        bot.as_uuid(),
        repos
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| order!(r))
    .collect())
}

/// The open orders `creator` delegated, in every repository.
pub async fn open_by_creator(
    exec: impl PgExecutor<'_>,
    creator: UserId,
) -> Result<Vec<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE creator_id = $1 AND state = 'open'
         ORDER BY created_at, id LIMIT 1000",
        creator.as_uuid()
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| order!(r))
    .collect())
}

/// The open order of an issue or merge request, if any.
pub async fn open_for_target(
    exec: impl PgExecutor<'_>,
    issue: Option<uuid::Uuid>,
    mr: Option<uuid::Uuid>,
) -> Result<Option<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE state = 'open'
           AND (issue_id = $1 OR mr_id = $2)",
        issue,
        mr
    )
    .fetch_optional(exec)
    .await?
    .map(|r| order!(r)))
}

/// The newest order of an issue or merge request, open or ended.
pub async fn latest_for_target(
    exec: impl PgExecutor<'_>,
    issue: Option<uuid::Uuid>,
    mr: Option<uuid::Uuid>,
) -> Result<Option<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE issue_id = $1 OR mr_id = $2
         ORDER BY created_at DESC, id DESC LIMIT 1",
        issue,
        mr
    )
    .fetch_optional(exec)
    .await?
    .map(|r| order!(r)))
}

/// Ends an open order; false if it had ended already.
pub async fn end(
    exec: impl PgExecutor<'_>,
    id: uuid::Uuid,
    (reason, cause): (&str, Option<&str>),
    by: Option<UserId>,
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "UPDATE work_orders
            SET state = 'ended', end_reason = $2, end_cause = $3, ended_by = $4, ended_at = now()
          WHERE id = $1 AND state = 'open'",
        id,
        reason,
        cause,
        by.map(|u| *u.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Records a decision under an order.
pub async fn insert_event(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    (action, decision, policy): (&str, &str, Option<&str>),
    target: Option<&str>,
    actor: Option<UserId>,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO work_order_events (id, order_id, action, decision, policy, target, actor_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        uuid::Uuid::now_v7(),
        order,
        action,
        decision,
        policy,
        target,
        actor.map(|u| *u.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Records that the time for CI is used up, once for each run it stops.
pub async fn note_stopped_run(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    run: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO work_order_events (id, order_id, action, decision, policy, target)
         SELECT $1, $2, 'ci.run', 'denied', 'order.budget.ci_minutes', $3
         WHERE NOT EXISTS (SELECT 1 FROM work_order_events
             WHERE order_id = $2 AND action = 'ci.run' AND target = $3)",
        uuid::Uuid::now_v7(),
        order,
        run
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// How many seconds CI has worked for an order.
pub async fn ci_seconds(exec: impl PgExecutor<'_>, order: uuid::Uuid) -> Result<i64, DbError> {
    let seconds = sqlx::query_scalar!(
        r#"SELECT seconds AS "seconds!" FROM work_order_ci WHERE id = $1"#,
        order
    );
    Ok(seconds.fetch_optional(exec).await?.unwrap_or(0))
}

/// An order's events, oldest first.
pub async fn events(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    offset: i64,
    limit: i64,
) -> Result<Vec<Event>, DbError> {
    Ok(sqlx::query!(
        "SELECT id, action, decision, policy, target, actor_id, detail, created_at
           FROM work_order_events WHERE order_id = $1
          ORDER BY created_at, id OFFSET $2 LIMIT $3",
        order,
        offset,
        limit
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| Event {
        id: r.id,
        action: r.action,
        decision: r.decision,
        policy: r.policy,
        target: r.target,
        actor_id: r.actor_id.map(UserId::from_uuid),
        detail: r.detail,
        created_at: r.created_at,
    })
    .collect())
}

/// Records that the order's task token got the instruction files in
/// `detail` (`{branch, commit, files}`) from `commit`.
pub async fn insert_delivery(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    commit: &str,
    detail: &serde_json::Value,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO work_order_events (id, order_id, action, decision, target, detail)
         VALUES ($1, $2, 'instructions.deliver', 'allowed', $3, $4)",
        uuid::Uuid::now_v7(),
        order,
        commit,
        detail
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The detail of the order's last delivery of instructions from `branch`.
pub async fn last_delivery(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    branch: &str,
) -> Result<Option<serde_json::Value>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT detail AS \"detail!\" FROM work_order_events
          WHERE order_id = $1 AND action = 'instructions.deliver' AND detail->>'branch' = $2
          ORDER BY created_at DESC, id DESC LIMIT 1",
        order,
        branch
    )
    .fetch_optional(exec)
    .await?)
}

/// A task token that may still be used, with its order.
#[derive(Debug, Clone)]
pub struct ActiveTaskToken {
    pub id: uuid::Uuid,
    pub order_id: uuid::Uuid,
    pub repo_id: RepoId,
    pub bot_id: UserId,
    pub last_used_at: Option<OffsetDateTime>,
}

/// Issues a task token for an open order: revokes the order's earlier
/// ones, stores the new one, and marks the order claimed. If a CI job
/// claims it, the token ends with that job. Run it in a transaction.
pub async fn claim(
    tx: &mut sqlx::PgConnection,
    order: uuid::Uuid,
    (prefix, hash): (&str, &[u8]),
    expires_at: OffsetDateTime,
    job: Option<uuid::Uuid>,
) -> Result<uuid::Uuid, DbError> {
    sqlx::query!(
        "UPDATE task_tokens SET revoked_at = now() WHERE order_id = $1 AND revoked_at IS NULL",
        order
    )
    .execute(&mut *tx)
    .await?;
    let id = uuid::Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO task_tokens (id, order_id, token_prefix, token_hash, expires_at, ci_job_id)
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        order,
        prefix,
        hash,
        expires_at,
        job
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE work_orders SET claimed_at = coalesce(claimed_at, now()) WHERE id = $1",
        order
    )
    .execute(&mut *tx)
    .await?;
    Ok(id)
}

/// The task token with this storage hash, if it's unrevoked, unexpired,
/// its order is open and within its time, and the CI job that claimed it,
/// if one did, still runs.
pub async fn find_task_token(
    exec: impl PgExecutor<'_>,
    hash: &[u8],
) -> Result<Option<ActiveTaskToken>, DbError> {
    Ok(sqlx::query!(
        "SELECT t.id, t.order_id, o.repo_id, o.bot_id, t.last_used_at
           FROM task_tokens t JOIN work_orders o ON o.id = t.order_id
          WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND t.expires_at > now()
            AND o.state = 'open' AND o.expires_at > now()
            AND (t.ci_job_id IS NULL OR EXISTS (
                SELECT 1 FROM ci_jobs j WHERE j.id = t.ci_job_id AND j.state = 'running'))",
        hash
    )
    .fetch_optional(exec)
    .await?
    .map(|r| ActiveTaskToken {
        id: r.id,
        order_id: r.order_id,
        repo_id: RepoId::from_uuid(r.repo_id),
        bot_id: UserId::from_uuid(r.bot_id),
        last_used_at: r.last_used_at,
    }))
}

/// Records that a task token was used.
pub async fn touch_task_token(exec: impl PgExecutor<'_>, id: uuid::Uuid) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE task_tokens SET last_used_at = now() WHERE id = $1",
        id
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// How many merge requests of the repository whose source is a branch
/// under `prefix` (a full ref name such as `refs/heads/wo/3/`) are open,
/// and how many revisions all of them have, open or not.
pub async fn order_mr_usage(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    prefix: &[u8],
) -> Result<(i64, i64), DbError> {
    let r = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE m.state = 'open') AS "open!",
                  coalesce(sum((SELECT count(*) FROM mr_revisions r WHERE r.mr_id = m.id)), 0)::bigint
                    AS "revisions!"
             FROM merge_requests m
            WHERE m.repo_id = $1 AND m.source_repo_id = $1 AND position($2::bytea in m.source_ref) = 1"#,
        repo.as_uuid(),
        prefix
    )
    .fetch_one(exec)
    .await?;
    Ok((r.open, r.revisions))
}

/// Whether `oid` is the head of a revision of a merge request whose
/// source is a branch under `prefix` in the repository.
pub async fn is_order_head(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    prefix: &[u8],
    oid: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM mr_revisions r JOIN merge_requests m ON m.id = r.mr_id
              WHERE m.repo_id = $1 AND m.source_repo_id = $1
                AND position($2::bytea in m.source_ref) = 1 AND r.head_oid = $3) AS "e!""#,
        repo.as_uuid(),
        prefix,
        oid
    )
    .fetch_one(exec)
    .await?)
}

/// The source refs of the open merge requests whose source is a branch
/// under `prefix` in the repository.
pub async fn open_order_sources(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    prefix: &[u8],
) -> Result<Vec<Vec<u8>>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT source_ref FROM merge_requests
          WHERE repo_id = $1 AND source_repo_id = $1 AND state = 'open'
            AND position($2::bytea in source_ref) = 1",
        repo.as_uuid(),
        prefix
    )
    .fetch_all(exec)
    .await?)
}

/// Open orders whose time has passed.
pub async fn due(exec: impl PgExecutor<'_>) -> Result<Vec<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE state = 'open' AND expires_at <= now() LIMIT 1000"
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| order!(r))
    .collect())
}

/// Every open order, at most 10,000.
pub async fn open_all(exec: impl PgExecutor<'_>) -> Result<Vec<WorkOrder>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_orders WHERE state = 'open' ORDER BY created_at LIMIT 10000"
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| order!(r))
    .collect())
}

/// The numbers of the repository's merge requests whose source is a
/// branch under `prefix`, oldest first.
pub async fn order_mr_numbers(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    prefix: &[u8],
) -> Result<Vec<i32>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT number FROM merge_requests
          WHERE repo_id = $1 AND source_repo_id = $1 AND position($2::bytea in source_ref) = 1
          ORDER BY number",
        repo.as_uuid(),
        prefix
    )
    .fetch_all(exec)
    .await?)
}

/// One version of an order's plan.
#[derive(Debug, Clone)]
pub struct Plan {
    pub id: uuid::Uuid,
    pub order_id: uuid::Uuid,
    pub version: i32,
    pub author_id: Option<UserId>,
    pub origin: String,
    pub approach: String,
    pub paths: Vec<String>,
    pub tests: Vec<String>,
    /// `[{text, context}]`.
    pub criteria: serde_json::Value,
    pub questions: Option<String>,
    pub approved_by: Option<UserId>,
    pub approved_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// A new plan version; the caller has checked every field.
#[derive(Debug, Clone)]
pub struct NewPlan<'a> {
    pub order_id: uuid::Uuid,
    pub author_id: UserId,
    pub origin: &'a str,
    pub approach: &'a str,
    pub paths: &'a [String],
    pub tests: &'a [String],
    pub criteria: &'a serde_json::Value,
    pub questions: Option<&'a str>,
}

macro_rules! plan {
    ($r:expr) => {{
        let r = $r;
        Plan {
            id: r.id,
            order_id: r.order_id,
            version: r.version,
            author_id: r.author_id.map(UserId::from_uuid),
            origin: r.origin,
            approach: r.approach,
            paths: r.paths,
            tests: r.tests,
            criteria: r.criteria,
            questions: r.questions,
            approved_by: r.approved_by.map(UserId::from_uuid),
            approved_at: r.approved_at,
            created_at: r.created_at,
        }
    }};
}

/// Adds the order's next plan version. Locks the order's row, so two
/// submissions get distinct versions.
pub async fn insert_plan(tx: &mut sqlx::PgConnection, p: &NewPlan<'_>) -> Result<Plan, DbError> {
    sqlx::query!(
        "SELECT id FROM work_orders WHERE id = $1 FOR UPDATE",
        p.order_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let r = sqlx::query!(
        "INSERT INTO work_order_plans (id, order_id, version, author_id, origin, approach, paths,
             tests, criteria, questions)
         VALUES ($1, $2, (SELECT coalesce(max(version), 0) + 1 FROM work_order_plans
                           WHERE order_id = $2), $3, $4, $5, $6, $7, $8, $9)
         RETURNING *",
        uuid::Uuid::now_v7(),
        p.order_id,
        p.author_id.as_uuid(),
        p.origin,
        p.approach,
        p.paths,
        p.tests,
        p.criteria,
        p.questions
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(plan!(r))
}

/// An order's plan versions, oldest first.
pub async fn plans(exec: impl PgExecutor<'_>, order: uuid::Uuid) -> Result<Vec<Plan>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_order_plans WHERE order_id = $1 ORDER BY version",
        order
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(|r| plan!(r))
    .collect())
}

/// The newest approved plan version of an order, if any.
pub async fn approved_plan(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
) -> Result<Option<Plan>, DbError> {
    Ok(sqlx::query!(
        "SELECT * FROM work_order_plans WHERE order_id = $1 AND approved_at IS NOT NULL
         ORDER BY version DESC LIMIT 1",
        order
    )
    .fetch_optional(exec)
    .await?
    .map(|r| plan!(r)))
}

/// Approves plan version `version` of an order if it's the newest and
/// not approved yet; the approved version, or `None` if it wasn't.
pub async fn approve_plan(
    exec: impl PgExecutor<'_>,
    order: uuid::Uuid,
    version: i32,
    by: UserId,
) -> Result<Option<Plan>, DbError> {
    Ok(sqlx::query!(
        "UPDATE work_order_plans SET approved_by = $3, approved_at = now()
          WHERE order_id = $1 AND version = $2 AND approved_at IS NULL
            AND version = (SELECT max(version) FROM work_order_plans WHERE order_id = $1)
          RETURNING *",
        order,
        version,
        by.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .map(|r| plan!(r)))
}
