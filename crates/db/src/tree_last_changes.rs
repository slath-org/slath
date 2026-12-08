// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The cache of tree views' last change per entry: derived from Git,
//! written only by that computation, dropped by reconciling.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;

use crate::DbError;

/// The cached entries of `dir` at `commit`, if computed.
pub async fn get(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
    dir: &[u8],
) -> Result<Option<serde_json::Value>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT entries FROM tree_last_changes WHERE repo_id = $1 AND commit_oid = $2 AND dir = $3",
        repo.as_uuid(),
        commit,
        dir
    )
    .fetch_optional(exec)
    .await?)
}

/// Stores computed entries; a row computed meanwhile stays.
pub async fn put(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
    dir: &[u8],
    entries: &serde_json::Value,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO tree_last_changes (repo_id, commit_oid, dir, entries) VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
        repo.as_uuid(),
        commit,
        dir,
        entries
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Keeps the newest `keep` rows of each repository; returns how many
/// went.
pub async fn prune(exec: impl PgExecutor<'_>, keep: i64) -> Result<u64, DbError> {
    let done = sqlx::query!(
        "DELETE FROM tree_last_changes t USING (
             SELECT repo_id, commit_oid, dir,
                    row_number() OVER (PARTITION BY repo_id ORDER BY created_at DESC) AS n
             FROM tree_last_changes) o
         WHERE t.repo_id = o.repo_id AND t.commit_oid = o.commit_oid AND t.dir = o.dir AND o.n > $1",
        keep
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected())
}

/// Drops a repository's rows (reconciling).
pub async fn delete_repo(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<u64, DbError> {
    let done = sqlx::query!(
        "DELETE FROM tree_last_changes WHERE repo_id = $1",
        repo.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected())
}
