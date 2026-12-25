// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository decides about CI.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;

use crate::DbError;

/// Whether workflows are also read from `.github/workflows`.
pub async fn reads_github_workflows(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<bool, DbError> {
    let reads = sqlx::query_scalar!(
        "SELECT read_github_workflows FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(reads.unwrap_or(false))
}

/// Returns whether that changed anything.
pub async fn set_reads_github_workflows(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    reads: bool,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE repositories SET read_github_workflows = $2, updated_at = now()
         WHERE id = $1 AND read_github_workflows <> $2",
        repo.as_uuid(),
        reads
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}
