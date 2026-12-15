// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tag rules: who may create, and who may move or delete, the tags
//! matching a pattern.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRule {
    pub id: uuid::Uuid,
    /// A glob on the short tag name.
    pub pattern: String,
    /// `write`, `maintain`, `admin`, or `nobody`.
    pub create_role: String,
    /// `maintain`, `admin`, or `nobody` (immutable tags).
    pub change_role: String,
    /// Teams whose members may also do what the roles allow to anyone.
    pub teams: Vec<uuid::Uuid>,
    pub created_at: OffsetDateTime,
}

pub async fn list(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<Vec<TagRule>, DbError> {
    Ok(sqlx::query_as!(
        TagRule,
        "SELECT id, pattern, create_role, change_role, teams, created_at
         FROM tag_rules WHERE repo_id = $1 ORDER BY pattern",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// Creates or replaces the rule for `pattern`.
pub async fn upsert(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    pattern: &str,
    create_role: &str,
    change_role: &str,
    teams: &[uuid::Uuid],
) -> Result<uuid::Uuid, DbError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO tag_rules (id, repo_id, pattern, create_role, change_role, teams)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (repo_id, pattern) DO UPDATE SET create_role = EXCLUDED.create_role,
             change_role = EXCLUDED.change_role, teams = EXCLUDED.teams
         RETURNING id",
        uuid::Uuid::now_v7(),
        repo.as_uuid(),
        pattern,
        create_role,
        change_role,
        teams
    )
    .fetch_one(exec)
    .await?)
}

pub async fn delete(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    id: uuid::Uuid,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM tag_rules WHERE id = $1 AND repo_id = $2",
        id,
        repo.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}
