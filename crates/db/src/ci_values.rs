// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The secrets and variables of CI. Those of a repository come before those
//! of its organization with the same name.

use slath_core::ids::{OrgId, RepoId};
use sqlx::{PgConnection, PgExecutor};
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

/// The repositories of an organization that get a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRepos {
    /// Later ones too.
    All,
    /// Their names, in order.
    Chosen(Vec<String>),
}

/// What can be told about a secret.
#[derive(Debug, Clone)]
pub struct SecretInfo {
    pub name: String,
    /// When its value was set.
    pub updated_at: OffsetDateTime,
    /// `None` if it's a repository's own.
    pub repos: Option<SecretRepos>,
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
    let rows = sqlx::query!(
        r#"SELECT s.name, s.updated_at, s.all_repos,
                  ARRAY(SELECT r.name::text FROM ci_secret_repos c
                        JOIN repositories r ON r.id = c.repo_id
                        WHERE c.secret_id = s.id AND r.state <> 'deleting'
                        ORDER BY r.name) AS "chosen!"
           FROM ci_secrets s WHERE s.repo_id = $1 OR s.org_id = $2 ORDER BY s.name"#,
        repo,
        org
    )
    .fetch_all(exec)
    .await?;
    let secrets = rows.into_iter().map(|row| SecretInfo {
        name: row.name,
        updated_at: row.updated_at,
        repos: org.map(|_| {
            if row.all_repos {
                SecretRepos::All
            } else {
                SecretRepos::Chosen(row.chosen)
            }
        }),
    });
    Ok(secrets.collect())
}

/// The ID of a secret, which nobody else changes until the transaction ends.
pub async fn lock_secret(
    exec: impl PgExecutor<'_>,
    owner: Owner,
    name: &str,
) -> Result<Option<Uuid>, DbError> {
    let (repo, org) = owner.ids();
    Ok(sqlx::query_scalar!(
        "SELECT id FROM ci_secrets WHERE (repo_id = $1 OR org_id = $2) AND name = $3 FOR UPDATE",
        repo,
        org,
        name
    )
    .fetch_optional(exec)
    .await?)
}

/// The repositories of an organization with these names, however they're
/// spelled.
pub async fn repos_named(
    exec: impl PgExecutor<'_>,
    org: OrgId,
    names: &[String],
) -> Result<Vec<(RepoId, String)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.id, r.name::text AS "name!" FROM repositories r
           JOIN organizations o ON o.namespace_id = r.namespace_id
           WHERE o.id = $1 AND r.state <> 'deleting' AND r.name = ANY($2::text[]::citext[])"#,
        org.as_uuid(),
        names
    )
    .fetch_all(exec)
    .await?;
    let repos = rows.into_iter();
    Ok(repos
        .map(|row| (RepoId::from_uuid(row.id), row.name))
        .collect())
}

/// The names of an organization's repositories, those in `first` first.
pub async fn repo_names(
    exec: impl PgExecutor<'_>,
    org: OrgId,
    first: &[String],
    limit: i64,
) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT r.name::text AS "name!" FROM repositories r
           JOIN organizations o ON o.namespace_id = r.namespace_id
           WHERE o.id = $1 AND r.state <> 'deleting'
           ORDER BY r.name = ANY($2::text[]::citext[]) DESC, r.name LIMIT $3"#,
        org.as_uuid(),
        first,
        limit
    )
    .fetch_all(exec)
    .await?)
}

/// What a new choice of repositories changes.
#[derive(Debug, Default)]
pub struct Rechosen {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// Chooses who gets a secret: these repositories, or with `None` all.
pub async fn choose_repos(
    tx: &mut PgConnection,
    secret: Uuid,
    repos: Option<&[RepoId]>,
) -> Result<Rechosen, DbError> {
    let chosen: Vec<Uuid> = repos
        .unwrap_or_default()
        .iter()
        .map(|r| *r.as_uuid())
        .collect();
    sqlx::query!(
        "UPDATE ci_secrets SET all_repos = $2 WHERE id = $1",
        secret,
        repos.is_none()
    )
    .execute(&mut *tx)
    .await?;
    let removed = sqlx::query_scalar!(
        r#"DELETE FROM ci_secret_repos c USING repositories r
           WHERE c.secret_id = $1 AND c.repo_id <> ALL($2) AND r.id = c.repo_id
           RETURNING r.name::text AS "name!""#,
        secret,
        &chosen
    )
    .fetch_all(&mut *tx)
    .await?;
    let added = sqlx::query_scalar!(
        r#"WITH new AS (
               INSERT INTO ci_secret_repos (secret_id, repo_id)
               SELECT $1, repo FROM unnest($2::uuid[]) AS repo
               ON CONFLICT DO NOTHING RETURNING repo_id
           )
           SELECT r.name::text AS "name!" FROM new JOIN repositories r ON r.id = new.repo_id
           ORDER BY r.name"#,
        secret,
        &chosen
    )
    .fetch_all(&mut *tx)
    .await?;
    Ok(Rechosen { added, removed })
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
         JOIN ci_secrets s ON s.repo_id = r.id
             OR s.org_id = o.id AND (s.all_repos OR EXISTS (
                 SELECT 1 FROM ci_secret_repos c WHERE c.secret_id = s.id AND c.repo_id = r.id))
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
