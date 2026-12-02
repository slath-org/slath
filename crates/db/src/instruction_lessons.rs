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
