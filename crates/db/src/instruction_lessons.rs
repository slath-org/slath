// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review lessons: which review thread a merge request that changes an
//! agent instruction file came from.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// Records that merge request `mr` came from `thread`.
pub async fn insert(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    mr: MergeRequestId,
    thread: uuid::Uuid,
    path: &str,
    commit_oid: &str,
    by: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO instruction_lessons (mr_id, repo_id, thread_id, path, commit_oid, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
        mr.as_uuid(),
        repo.as_uuid(),
        thread,
        path,
        commit_oid,
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A merge request made from a thread, as the thread shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FromThread {
    pub thread: uuid::Uuid,
    pub number: i32,
    pub state: String,
}

/// The merge requests made from the threads of merge request `mr`, oldest
/// first.
pub async fn from_threads_of(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<FromThread>, DbError> {
    let rows = sqlx::query!(
        "SELECT l.thread_id, m.number, m.state
         FROM instruction_lessons l
         JOIN mr_threads t ON t.id = l.thread_id
         JOIN merge_requests m ON m.id = l.mr_id
         WHERE t.mr_id = $1
         ORDER BY l.created_at, m.number",
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| FromThread {
            thread: r.thread_id,
            number: r.number,
            state: r.state,
        })
        .collect())
}
