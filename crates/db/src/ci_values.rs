// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The secrets and variables of CI. Those of a repository come before those
//! of its organization with the same name.

use slath_core::ids::{OrgId, RepoId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Org(OrgId),
    Repo(RepoId),
}

impl Owner {
    /// Its columns: repository and organization.
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Org(id) => (None, Some(*id.as_uuid())),
            Self::Repo(id) => (Some(*id.as_uuid()), None),
        }
    }
}

/// What can be told about a secret.
#[derive(Debug, Clone)]
pub struct SecretInfo {
    pub name: String,
    pub updated_at: OffsetDateTime,
}

/// An encrypted secret, bound to its ID.
#[derive(Debug, Clone)]
pub struct SealedSecret {
    pub id: Uuid,
    pub name: String,
    pub value_enc: Vec<u8>,
    pub key_id: String,
}

#[derive(Debug, Clone)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub expose_to_external: bool,
    pub updated_at: OffsetDateTime,
}

/// Stores a secret in place of the one with its name. Returns whether the
/// owner has room for it.
pub async fn set_secret(
    exec: impl PgExecutor<'_>,
    owner: Owner,
    secret: &SealedSecret,
    most: i64,
) -> Result<bool, DbError> {
    let (repo, org) = owner.ids();
    let done = sqlx::query!(
        "INSERT INTO ci_secrets (id, repo_id, org_id, name, value_enc, key_id)
         SELECT $1, $2, $3, $4, $5, $6
         WHERE (SELECT count(*) FROM ci_secrets
                WHERE (repo_id = $2 OR org_id = $3) AND name <> $4) < $7
         ON CONFLICT (repo_id, org_id, name) DO UPDATE
             SET id = EXCLUDED.id, value_enc = EXCLUDED.value_enc, key_id = EXCLUDED.key_id,
                 updated_at = now()",
        secret.id,
        repo,
        org,
        secret.name,
        secret.value_enc,
        secret.key_id,
        most
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn secrets(exec: impl PgExecutor<'_>, owner: Owner) -> Result<Vec<SecretInfo>, DbError> {
    let (repo, org) = owner.ids();
    Ok(sqlx::query_as!(
        SecretInfo,
        "SELECT name, updated_at FROM ci_secrets WHERE repo_id = $1 OR org_id = $2 ORDER BY name",
        repo,
        org
    )
    .fetch_all(exec)
    .await?)
}

/// Returns whether there was one.
pub async fn delete_secret(
    exec: impl PgExecutor<'_>,
    owner: Owner,
    name: &str,
) -> Result<bool, DbError> {
    let (repo, org) = owner.ids();
    let done = sqlx::query!(
        "DELETE FROM ci_secrets WHERE (repo_id = $1 OR org_id = $2) AND name = $3",
        repo,
        org,
        name
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The secrets for a job of the repository: those with these names, or all.
pub async fn secrets_for(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    names: Option<&[String]>,
) -> Result<Vec<SealedSecret>, DbError> {
    Ok(sqlx::query_as!(
        SealedSecret,
        "SELECT DISTINCT ON (s.name) s.id, s.name, s.value_enc, s.key_id
         FROM repositories r
         LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
         JOIN ci_secrets s ON s.repo_id = r.id OR s.org_id = o.id
         WHERE r.id = $1 AND ($2::text[] IS NULL OR s.name = ANY($2))
         ORDER BY s.name, s.repo_id NULLS LAST",
        repo.as_uuid(),
        names as Option<&[String]>
    )
    .fetch_all(exec)
    .await?)
}

/// Stores a variable in place of the one with its name. Returns whether the
/// owner has room for it.
pub async fn set_variable(
    exec: impl PgExecutor<'_>,
    owner: Owner,
    (name, value, expose_to_external): (&str, &str, bool),
    most: i64,
) -> Result<bool, DbError> {
    let (repo, org) = owner.ids();
    let done = sqlx::query!(
        "INSERT INTO ci_variables (id, repo_id, org_id, name, value, expose_to_external)
         SELECT $1, $2, $3, $4, $5, $6
         WHERE (SELECT count(*) FROM ci_variables
                WHERE (repo_id = $2 OR org_id = $3) AND name <> $4) < $7
         ON CONFLICT (repo_id, org_id, name) DO UPDATE
             SET value = EXCLUDED.value, expose_to_external = EXCLUDED.expose_to_external,
                 updated_at = now()",
        Uuid::now_v7(),
        repo,
        org,
        name,
        value,
        expose_to_external,
        most
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn variables(exec: impl PgExecutor<'_>, owner: Owner) -> Result<Vec<Variable>, DbError> {
    let (repo, org) = owner.ids();
    Ok(sqlx::query_as!(
        Variable,
        "SELECT name, value, expose_to_external, updated_at FROM ci_variables
         WHERE repo_id = $1 OR org_id = $2 ORDER BY name",
        repo,
        org
    )
    .fetch_all(exec)
    .await?)
}

/// Returns whether there was one.
pub async fn delete_variable(
    exec: impl PgExecutor<'_>,
    owner: Owner,
    name: &str,
) -> Result<bool, DbError> {
    let (repo, org) = owner.ids();
    let done = sqlx::query!(
        "DELETE FROM ci_variables WHERE (repo_id = $1 OR org_id = $2) AND name = $3",
        repo,
        org,
        name
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The names and values for a run of the repository. An external run gets
/// only what's exposed to it, and nothing in place of what isn't.
pub async fn variables_for(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    is_external: bool,
) -> Result<Vec<(String, String)>, DbError> {
    let rows = sqlx::query!(
        "SELECT name, value FROM (
             SELECT DISTINCT ON (v.name) v.name, v.value, v.expose_to_external
             FROM repositories r
             LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
             JOIN ci_variables v ON v.repo_id = r.id OR v.org_id = o.id
             WHERE r.id = $1
             ORDER BY v.name, v.repo_id NULLS LAST
         ) v
         WHERE v.expose_to_external OR NOT $2",
        repo.as_uuid(),
        is_external
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|row| (row.name, row.value)).collect())
}
