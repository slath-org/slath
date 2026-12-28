// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workflows whose jobs may claim the work orders of a bot.

use slath_core::ids::{RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// A workflow that a bot trusts.
#[derive(Debug, Clone)]
pub struct BotWorkflow {
    pub id: Uuid,
    /// `namespace/name`.
    pub repo: String,
    pub path: String,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
}

/// Those of a bot, by repository and file.
pub async fn of_bot(exec: impl PgExecutor<'_>, bot: UserId) -> Result<Vec<BotWorkflow>, DbError> {
    let all = sqlx::query_as!(
        BotWorkflow,
        r#"SELECT w.id, n.name::text || '/' || p.name::text AS "repo!", w.path, w.created_at,
             w.last_used_at
         FROM bot_workflows w
         JOIN repositories p ON p.id = w.repo_id
         JOIN namespaces n ON n.id = p.namespace_id
         WHERE w.bot_id = $1 ORDER BY 2, w.path"#,
        bot.as_uuid()
    );
    Ok(all.fetch_all(exec).await?)
}

/// Adds one, unless the bot has `most` already. One that's there stays.
pub async fn add(
    exec: impl PgExecutor<'_>,
    bot: UserId,
    repo: RepoId,
    path: &str,
    most: i64,
) -> Result<bool, DbError> {
    let added = sqlx::query!(
        "INSERT INTO bot_workflows (id, bot_id, repo_id, path) SELECT $1, $2, $3, $4
         WHERE (SELECT count(*) FROM bot_workflows WHERE bot_id = $2) < $5
         ON CONFLICT (bot_id, repo_id, path) DO UPDATE SET path = excluded.path",
        Uuid::now_v7(),
        bot.as_uuid(),
        repo.as_uuid(),
        path,
        most
    );
    Ok(added.execute(exec).await?.rows_affected() > 0)
}

/// Removes one of a bot, and returns its repository and file.
pub async fn remove(
    exec: impl PgExecutor<'_>,
    bot: UserId,
    id: Uuid,
) -> Result<Option<(RepoId, String)>, DbError> {
    let gone = sqlx::query!(
        "DELETE FROM bot_workflows WHERE bot_id = $1 AND id = $2 RETURNING repo_id, path",
        bot.as_uuid(),
        id
    );
    let gone = gone.fetch_optional(exec).await?;
    Ok(gone.map(|row| (RepoId::from_uuid(row.repo_id), row.path)))
}

/// A running job that acts for a bot.
#[derive(Debug, Clone, Copy)]
pub struct Actor {
    pub job: Uuid,
    pub repo: RepoId,
    pub bot: UserId,
}

/// The job that got this identity, if it still runs and the bot trusts its
/// workflow. Only a run of the default branch counts: everyone who may push
/// can change the workflow on a branch of their own.
pub async fn actor(
    exec: impl PgExecutor<'_>,
    identity: Uuid,
    audience: &str,
    bot: &str,
) -> Result<Option<Actor>, DbError> {
    let row = sqlx::query!(
        "SELECT j.id, j.repo_id, w.bot_id
         FROM ci_identities i
         JOIN ci_jobs j ON j.id = i.job_id
         JOIN workflow_runs r ON r.id = j.run_id
         JOIN repositories p ON p.id = j.repo_id
         JOIN bot_workflows w ON w.repo_id = j.repo_id AND w.path = r.workflow_path
         JOIN users u ON u.id = w.bot_id
         JOIN namespaces n ON n.id = u.namespace_id
         WHERE i.id = $1 AND i.audience = $2 AND n.name = $3::text::citext
           AND j.state = 'running' AND j.trust = 'trusted'
           AND j.started_at > now() - make_interval(mins => j.timeout_minutes + 10)
           AND r.mr_id IS NULL
           AND r.ref = convert_to('refs/heads/' || p.default_branch, 'UTF8')",
        identity,
        audience,
        bot
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| Actor {
        job: row.id,
        repo: RepoId::from_uuid(row.repo_id),
        bot: UserId::from_uuid(row.bot_id),
    }))
}

/// Lets a running job work on an order, whose CI budget then pays for it.
/// Returns the number of its run, or nothing if it works on another order.
pub async fn take(
    tx: &mut sqlx::PgConnection,
    job: Uuid,
    order: Uuid,
    bot: UserId,
) -> Result<Option<i32>, DbError> {
    let run = sqlx::query_scalar!(
        "UPDATE ci_jobs j SET work_order_id = $2 FROM workflow_runs r
         WHERE j.id = $1 AND r.id = j.run_id AND j.state = 'running'
           AND coalesce(j.work_order_id, $2) = $2
         RETURNING r.number",
        job,
        order
    );
    let Some(run) = run.fetch_optional(&mut *tx).await? else {
        return Ok(None);
    };
    sqlx::query!(
        "UPDATE bot_workflows w SET last_used_at = now()
         FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
         WHERE j.id = $1 AND w.bot_id = $2 AND w.repo_id = j.repo_id AND w.path = r.workflow_path",
        job,
        bot.as_uuid()
    )
    .execute(&mut *tx)
    .await?;
    Ok(Some(run))
}
