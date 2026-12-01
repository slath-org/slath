// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The commits that first reached a fork network in a bot's push.

use slath_core::ids::{RepoId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// How a bot's commits arrived.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Arrival {
    /// The work order whose task token pushed them.
    pub order: Option<uuid::Uuid>,
    /// Slath wrote them for the bot (suggestions, branch updates).
    pub written_by_slath: bool,
}

/// Records that `bot` brought `oids` into the network of `repo`. A commit
/// another bot brought first keeps that bot.
pub async fn insert(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    bot: UserId,
    oids: &[String],
    how: Arrival,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO bot_commits (network_id, oid, bot_id, order_id, written_by_slath)
         SELECT r.fork_network_id, o, $2, $4, $5 FROM repositories r, unnest($3::text[]) AS o
         WHERE r.id = $1
         ON CONFLICT DO NOTHING",
        repo.as_uuid(),
        bot.as_uuid(),
        oids,
        how.order,
        how.written_by_slath
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A bot's commit as it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCommit {
    pub oid: String,
    pub bot: String,
    /// The number of the work order whose task token pushed it.
    pub order: Option<i32>,
    pub written_by_slath: bool,
}

/// Of `oids`, the ones a bot brought into the network of `repo`, with how
/// they arrived. Deleted bots don't count.
pub async fn arrivals(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    oids: &[String],
) -> Result<Vec<BotCommit>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT b.oid AS "oid!", n.name::text AS "name!", o.number AS "order?", b.written_by_slath
           FROM bot_commits b
           JOIN repositories r ON r.fork_network_id = b.network_id
           JOIN users u ON u.id = b.bot_id
           JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN work_orders o ON o.id = b.order_id
           WHERE r.id = $1 AND b.oid = ANY($2::text[]) AND u.state <> 'deleted'"#,
        repo.as_uuid(),
        oids
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| BotCommit {
            oid: r.oid,
            bot: r.name,
            order: r.order,
            written_by_slath: r.written_by_slath,
        })
        .collect())
}
