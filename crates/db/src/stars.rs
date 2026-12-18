// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stars and visits: repositories a person marked to find them again, and
//! those they opened lately. Private to the person; the service leaves
//! out repositories they can no longer read.

use slath_core::ids::{RepoId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// Stars (`true`) or unstars a repository; both are idempotent.
pub async fn set(
    exec: impl PgExecutor<'_>,
    user: UserId,
    repo: RepoId,
    starred: bool,
) -> Result<(), DbError> {
    if starred {
        sqlx::query!(
            "INSERT INTO stars (user_id, repo_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            user.as_uuid(),
            repo.as_uuid()
        )
        .execute(exec)
        .await?;
    } else {
        sqlx::query!(
            "DELETE FROM stars WHERE user_id = $1 AND repo_id = $2",
            user.as_uuid(),
            repo.as_uuid()
        )
        .execute(exec)
        .await?;
    }
    Ok(())
}

/// Whether the person starred the repository.
pub async fn is_starred(
    exec: impl PgExecutor<'_>,
    user: UserId,
    repo: RepoId,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM stars WHERE user_id = $1 AND repo_id = $2) AS "e!""#,
        user.as_uuid(),
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// Notes that the person opened a repository now. A visit within the last
/// minute isn't written again; only the newest `keep` visits are kept.
pub async fn visit(
    exec: &sqlx::PgPool,
    user: UserId,
    repo: RepoId,
    keep: i64,
) -> Result<(), DbError> {
    let written = sqlx::query!(
        "INSERT INTO repo_visits (user_id, repo_id) VALUES ($1, $2)
         ON CONFLICT (user_id, repo_id) DO UPDATE SET visited_at = now()
           WHERE repo_visits.visited_at < now() - interval '1 minute'",
        user.as_uuid(),
        repo.as_uuid()
    )
    .execute(exec)
    .await?
    .rows_affected();
    if written > 0 {
        sqlx::query!(
            "DELETE FROM repo_visits WHERE user_id = $1 AND repo_id NOT IN (
                 SELECT repo_id FROM repo_visits WHERE user_id = $1
                 ORDER BY visited_at DESC LIMIT $2)",
            user.as_uuid(),
            keep
        )
        .execute(exec)
        .await?;
    }
    Ok(())
}
