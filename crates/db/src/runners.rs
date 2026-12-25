// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners and the tokens with which they register.

use slath_core::ids::{OrgId, RepoId, RunnerId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// Whose jobs a runner gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Instance,
    Org(OrgId),
    Repo(RepoId),
}

impl Scope {
    /// Its columns: repository and organization.
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Instance => (None, None),
            Self::Org(id) => (None, Some(*id.as_uuid())),
            Self::Repo(id) => (Some(*id.as_uuid()), None),
        }
    }

    fn from_ids(repo: Option<Uuid>, org: Option<Uuid>) -> Self {
        match (repo, org) {
            (Some(id), _) => Self::Repo(RepoId::from_uuid(id)),
            (None, Some(id)) => Self::Org(OrgId::from_uuid(id)),
            (None, None) => Self::Instance,
        }
    }
}

/// Stores a token with which one runner can register, and drops those that
/// have expired.
pub async fn add_registration(
    tx: &mut sqlx::PgConnection,
    token_hash: &[u8],
    scope: Scope,
    by: UserId,
    expires_at: OffsetDateTime,
) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM runner_registrations WHERE expires_at <= now()")
        .execute(&mut *tx)
        .await?;
    let (repo, org) = scope.ids();
    sqlx::query!(
        "INSERT INTO runner_registrations (token_hash, repo_id, org_id, created_by, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
        token_hash,
        repo,
        org,
        by.as_uuid(),
        expires_at
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// What a registration token is for, and who made it, while it can be used.
pub async fn registration(
    exec: impl PgExecutor<'_>,
    token_hash: &[u8],
) -> Result<Option<(Scope, UserId)>, DbError> {
    let row = sqlx::query!(
        "SELECT repo_id, org_id, created_by FROM runner_registrations
         WHERE token_hash = $1 AND expires_at > now()",
        token_hash
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| {
        let scope = Scope::from_ids(r.repo_id, r.org_id);
        (scope, UserId::from_uuid(r.created_by))
    }))
}

/// Uses up a registration token. Of two that try, one gets it.
pub async fn take_registration(
    exec: impl PgExecutor<'_>,
    token_hash: &[u8],
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM runner_registrations WHERE token_hash = $1 AND expires_at > now()",
        token_hash
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[derive(Debug, Clone)]
pub struct Runner {
    pub id: RunnerId,
    pub scope: Scope,
    pub name: String,
    pub labels: Vec<String>,
    /// `container` or `host`.
    pub mode: String,
    pub is_ephemeral: bool,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub accepts_external: bool,
    pub is_disabled: bool,
    pub created_at: OffsetDateTime,
    pub last_seen_at: Option<OffsetDateTime>,
}

pub struct NewRunner<'a> {
    pub id: RunnerId,
    pub scope: Scope,
    pub name: &'a str,
    pub labels: &'a [String],
    pub mode: &'a str,
    pub is_ephemeral: bool,
    pub os: &'a str,
    pub arch: &'a str,
    pub version: &'a str,
    pub credential_hash: &'a [u8],
    pub created_by: UserId,
}

pub async fn insert(exec: impl PgExecutor<'_>, runner: &NewRunner<'_>) -> Result<(), DbError> {
    let (repo, org) = runner.scope.ids();
    sqlx::query!(
        "INSERT INTO runners (id, repo_id, org_id, name, labels, mode, is_ephemeral, os, arch,
             version, credential_hash, created_by, last_seen_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())",
        runner.id.as_uuid(),
        repo,
        org,
        runner.name,
        runner.labels,
        runner.mode,
        runner.is_ephemeral,
        runner.os,
        runner.arch,
        runner.version,
        runner.credential_hash,
        runner.created_by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The runner with this credential.
pub async fn by_credential(
    exec: impl PgExecutor<'_>,
    credential_hash: &[u8],
) -> Result<Option<Runner>, DbError> {
    let row = sqlx::query!(
        "SELECT id, repo_id, org_id, name, labels, mode, is_ephemeral, os, arch, version,
             accepts_external, is_disabled, created_at, last_seen_at
         FROM runners WHERE credential_hash = $1",
        credential_hash
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| Runner {
        id: RunnerId::from_uuid(r.id),
        scope: Scope::from_ids(r.repo_id, r.org_id),
        name: r.name,
        labels: r.labels,
        mode: r.mode,
        is_ephemeral: r.is_ephemeral,
        os: r.os,
        arch: r.arch,
        version: r.version,
        accepts_external: r.accepts_external,
        is_disabled: r.is_disabled,
        created_at: r.created_at,
        last_seen_at: r.last_seen_at,
    }))
}
