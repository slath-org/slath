// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Accounts that people and organizations have blocked.

use slath_core::ids::{NamespaceId, OrgId, RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// A blocked account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub user: UserId,
    pub name: String,
    pub is_bot: bool,
    /// Who blocked it; `None` once their account is deleted.
    pub by: Option<String>,
    pub note: String,
    pub since: OffsetDateTime,
}

/// The newest first.
pub async fn list(
    exec: impl PgExecutor<'_>,
    namespace: NamespaceId,
    (offset, limit): (i64, i64),
) -> Result<Vec<Block>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT b.user_id, n.name::text AS "name!", u.kind = 'bot' AS "is_bot!", b.note, b.created_at,
                  (SELECT bn.name::text FROM users bu JOIN namespaces bn ON bn.id = bu.namespace_id
                   WHERE bu.id = b.blocked_by AND bu.state <> 'deleted') AS by
           FROM blocks b JOIN users u ON u.id = b.user_id JOIN namespaces n ON n.id = u.namespace_id
           WHERE b.namespace_id = $1
           ORDER BY b.created_at DESC, b.user_id OFFSET $2 LIMIT $3"#,
        namespace.as_uuid(),
        offset,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Block {
            user: UserId::from_uuid(r.user_id),
            name: r.name,
            is_bot: r.is_bot,
            by: r.by,
            note: r.note,
            since: r.created_at,
        })
        .collect())
}

/// Blocks an account, or changes the note about it. Says whether it wasn't
/// blocked before.
pub async fn put(
    exec: impl PgExecutor<'_>,
    namespace: NamespaceId,
    user: UserId,
    by: UserId,
    note: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"INSERT INTO blocks (namespace_id, user_id, blocked_by, note) VALUES ($1, $2, $3, $4)
           ON CONFLICT (namespace_id, user_id) DO UPDATE SET note = EXCLUDED.note
           RETURNING (xmax = 0) AS "is_new!""#,
        namespace.as_uuid(),
        user.as_uuid(),
        by.as_uuid(),
        note
    )
    .fetch_one(exec)
    .await?)
}

/// Says whether the account was blocked.
pub async fn delete(
    exec: impl PgExecutor<'_>,
    namespace: NamespaceId,
    user: UserId,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM blocks WHERE namespace_id = $1 AND user_id = $2",
        namespace.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Whether the account itself is blocked there.
pub async fn contains(
    exec: impl PgExecutor<'_>,
    namespace: NamespaceId,
    user: UserId,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM blocks WHERE namespace_id = $1 AND user_id = $2) AS "is!""#,
        namespace.as_uuid(),
        user.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// Whether the account, or the person whose bot it is, is blocked there.
pub async fn is_blocked(
    exec: impl PgExecutor<'_>,
    namespace: NamespaceId,
    user: UserId,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT slath_is_blocked($1, $2) AS "blocked!""#,
        namespace.as_uuid(),
        user.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// The same for the owner of a repository.
pub async fn is_blocked_at(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    user: UserId,
) -> Result<bool, DbError> {
    let blocked = sqlx::query_scalar!(
        r#"SELECT slath_is_blocked(namespace_id, $2) AS "blocked!" FROM repositories WHERE id = $1"#,
        repo.as_uuid(),
        user.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(blocked.unwrap_or(false))
}

/// The people who have blocked the account for themselves.
pub async fn people_who_blocked(
    exec: impl PgExecutor<'_>,
    user: UserId,
) -> Result<Vec<UserId>, DbError> {
    let ids = sqlx::query_scalar!(
        "SELECT p.id FROM blocks b JOIN users p ON p.namespace_id = b.namespace_id
         WHERE p.kind = 'human' AND b.user_id IN (
             SELECT $1::uuid
             UNION ALL
             SELECT u.bot_owner_id FROM users u
             WHERE u.id = $1 AND u.kind = 'bot' AND u.bot_owner_kind = 'user')",
        user.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// An organization's owners aren't blocked in it.
pub async fn forget_in_org(
    exec: impl PgExecutor<'_>,
    org: OrgId,
    user: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "DELETE FROM blocks WHERE user_id = $2
            AND namespace_id = (SELECT namespace_id FROM organizations WHERE id = $1)",
        org.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Forgets every block of an account that is deleted, and of its own.
pub async fn forget(exec: impl PgExecutor<'_>, user: UserId) -> Result<(), DbError> {
    sqlx::query!(
        "DELETE FROM blocks WHERE user_id = $1
            OR namespace_id = (SELECT namespace_id FROM users WHERE id = $1)",
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}
