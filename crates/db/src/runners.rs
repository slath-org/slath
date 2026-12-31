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
    pub(crate) fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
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
    (id, token_hash): (Uuid, &[u8]),
    scope: Scope,
    by: UserId,
    expires_at: OffsetDateTime,
    accepts_external: bool,
) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM runner_registrations WHERE expires_at <= now()")
        .execute(&mut *tx)
        .await?;
    let (repo, org) = scope.ids();
    sqlx::query!(
        "INSERT INTO runner_registrations
             (id, token_hash, repo_id, org_id, created_by, expires_at, accepts_external)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        token_hash,
        repo,
        org,
        by.as_uuid(),
        expires_at,
        accepts_external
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

/// What was decided when a registration token was made.
#[derive(Debug, Clone, Copy)]
pub struct Registration {
    pub id: Uuid,
    pub accepts_external: bool,
}

/// Uses up a registration token. Of two that try, one gets it.
pub async fn take_registration(
    exec: impl PgExecutor<'_>,
    token_hash: &[u8],
) -> Result<Option<Registration>, DbError> {
    let taken = sqlx::query_as!(
        Registration,
        "DELETE FROM runner_registrations WHERE token_hash = $1 AND expires_at > now()
         RETURNING id, accepts_external",
        token_hash
    );
    Ok(taken.fetch_optional(exec).await?)
}

/// Until when a registration token of the scope can be used, if nothing has
/// used it.
pub async fn registration_until(
    exec: impl PgExecutor<'_>,
    scope: Scope,
    id: Uuid,
) -> Result<Option<OffsetDateTime>, DbError> {
    let (repo, org) = scope.ids();
    let until = sqlx::query_scalar!(
        "SELECT expires_at FROM runner_registrations
         WHERE id = $1 AND repo_id IS NOT DISTINCT FROM $2 AND org_id IS NOT DISTINCT FROM $3
             AND expires_at > now()",
        id,
        repo,
        org
    );
    Ok(until.fetch_optional(exec).await?)
}

/// The runner of the scope that has used this registration token.
pub async fn registered(
    exec: impl PgExecutor<'_>,
    scope: Scope,
    registration: Uuid,
) -> Result<Option<RunnerId>, DbError> {
    let (repo, org) = scope.ids();
    let id = sqlx::query_scalar!(
        "SELECT id FROM runners
         WHERE registration_id = $1 AND repo_id IS NOT DISTINCT FROM $2
             AND org_id IS NOT DISTINCT FROM $3",
        registration,
        repo,
        org
    );
    Ok(id.fetch_optional(exec).await?.map(RunnerId::from_uuid))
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
    /// On the same machine as the server when it last asked for work.
    pub is_next_to_server: bool,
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
    pub is_next_to_server: bool,
    pub os: &'a str,
    pub arch: &'a str,
    pub version: &'a str,
    pub credential_hash: &'a [u8],
    pub created_by: UserId,
    /// Of the token with which it registered.
    pub registration: Registration,
}

pub async fn insert(exec: impl PgExecutor<'_>, runner: &NewRunner<'_>) -> Result<(), DbError> {
    let (repo, org) = runner.scope.ids();
    sqlx::query!(
        "INSERT INTO runners (id, repo_id, org_id, name, labels, mode, is_ephemeral, os, arch,
             version, credential_hash, created_by, registration_id, accepts_external,
             is_next_to_server, last_seen_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
             $14 AND $6 = 'container' AND NOT $15, $15, now())",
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
        runner.created_by.as_uuid(),
        runner.registration.id,
        runner.registration.accepts_external,
        runner.is_next_to_server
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
             accepts_external, is_next_to_server, is_disabled, created_at, last_seen_at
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
        is_next_to_server: r.is_next_to_server,
        is_disabled: r.is_disabled,
        created_at: r.created_at,
        last_seen_at: r.last_seen_at,
    }))
}

/// A runner and how many jobs it has.
#[derive(Debug, Clone)]
pub struct Listed {
    /// Also seen when it last reported about a job.
    pub runner: Runner,
    pub running_jobs: i64,
    /// What it told about its machine when it started.
    pub about: Option<serde_json::Value>,
    /// What it found when it examined itself.
    pub checks: Option<serde_json::Value>,
    pub checked_at: Option<OffsetDateTime>,
}

/// The runners of a scope by name, at most 500, or only one of them.
pub async fn list(
    exec: impl PgExecutor<'_>,
    scope: Scope,
    only: Option<RunnerId>,
) -> Result<Vec<Listed>, DbError> {
    let (repo, org) = scope.ids();
    let rows = sqlx::query!(
        r#"SELECT r.id, r.name, r.labels, r.mode, r.is_ephemeral, r.os, r.arch, r.version,
             r.accepts_external, r.is_next_to_server, r.is_disabled, r.created_at, busy.jobs AS "jobs!",
             greatest(r.last_seen_at, busy.last_report_at) AS last_seen_at,
             r.about, r.checks, r.checked_at
         FROM runners r CROSS JOIN LATERAL (
             SELECT count(*) AS jobs, max(last_report_at) AS last_report_at FROM ci_jobs
             WHERE runner_id = r.id AND state = 'running'
         ) busy
         WHERE r.repo_id IS NOT DISTINCT FROM $1 AND r.org_id IS NOT DISTINCT FROM $2
             AND ($3::uuid IS NULL OR r.id = $3)
         ORDER BY r.name, r.id LIMIT 500"#,
        repo,
        org,
        only.as_ref().map(RunnerId::as_uuid)
    )
    .fetch_all(exec)
    .await?;
    let listed = rows.into_iter().map(|r| Listed {
        running_jobs: r.jobs,
        about: r.about,
        checks: r.checks,
        checked_at: r.checked_at,
        runner: Runner {
            id: RunnerId::from_uuid(r.id),
            scope,
            name: r.name,
            labels: r.labels,
            mode: r.mode,
            is_ephemeral: r.is_ephemeral,
            os: r.os,
            arch: r.arch,
            version: r.version,
            accepts_external: r.accepts_external,
            is_next_to_server: r.is_next_to_server,
            is_disabled: r.is_disabled,
            created_at: r.created_at,
            last_seen_at: r.last_seen_at,
        },
    });
    Ok(listed.collect())
}

/// Changes the switches that are given. Returns whether anything is
/// different now.
pub async fn update(
    exec: impl PgExecutor<'_>,
    id: RunnerId,
    accepts_external: Option<bool>,
    is_disabled: Option<bool>,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE runners SET accepts_external = coalesce($2, accepts_external),
             is_disabled = coalesce($3, is_disabled)
         WHERE id = $1 AND (accepts_external, is_disabled)
             IS DISTINCT FROM (coalesce($2, accepts_external), coalesce($3, is_disabled))",
        id.as_uuid(),
        accepts_external,
        is_disabled
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Removes runners for one job that nobody has heard of for a day. Their
/// machines are gone, whether they've had a job or not.
pub async fn remove_abandoned(exec: impl PgExecutor<'_>) -> Result<(), DbError> {
    let removed = sqlx::query!(
        "DELETE FROM runners r
         WHERE is_ephemeral AND coalesce(last_seen_at, created_at) < now() - interval '1 day'
             AND NOT EXISTS (SELECT 1 FROM ci_jobs WHERE runner_id = r.id AND state = 'running')"
    );
    removed.execute(exec).await?;
    Ok(())
}

/// Keeps what a runner tells about its machine.
pub async fn set_about(
    exec: impl PgExecutor<'_>,
    id: RunnerId,
    about: &serde_json::Value,
) -> Result<(), DbError> {
    let set = sqlx::query!(
        "UPDATE runners SET about = $2 WHERE id = $1",
        id.as_uuid(),
        about
    );
    set.execute(exec).await?;
    Ok(())
}

/// Keeps what a runner has found when it examined itself.
pub async fn set_checks(
    exec: impl PgExecutor<'_>,
    id: RunnerId,
    checks: &serde_json::Value,
) -> Result<(), DbError> {
    let set = sqlx::query!(
        "UPDATE runners SET checks = $2, checked_at = now() WHERE id = $1",
        id.as_uuid(),
        checks
    );
    set.execute(exec).await?;
    Ok(())
}

/// Its credential is worth nothing from now on.
pub async fn delete(exec: impl PgExecutor<'_>, id: RunnerId) -> Result<bool, DbError> {
    let done = sqlx::query!("DELETE FROM runners WHERE id = $1", id.as_uuid())
        .execute(exec)
        .await?;
    Ok(done.rows_affected() > 0)
}
