// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The identities of CI jobs, and the keys that sign them.

use serde_json::Value;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone)]
pub struct Key {
    pub id: Uuid,
    pub public_key: Value,
    pub created_at: OffsetDateTime,
}

/// All keys, the oldest first.
pub async fn keys(exec: impl PgExecutor<'_>) -> Result<Vec<Key>, DbError> {
    let keys = sqlx::query_as!(
        Key,
        "SELECT id, public_key, created_at FROM ci_identity_keys ORDER BY created_at, id"
    );
    Ok(keys.fetch_all(exec).await?)
}

/// The encrypted private key, and the ID of the master key it needs.
pub async fn private_key(
    exec: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<(Vec<u8>, String)>, DbError> {
    let row = sqlx::query!(
        "SELECT value_enc, key_id FROM ci_identity_keys WHERE id = $1",
        id
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| (row.value_enc, row.key_id)))
}

/// Keeps others from changing the keys until the transaction ends.
pub async fn lock(exec: impl PgExecutor<'_>) -> Result<(), DbError> {
    sqlx::query!("SELECT pg_advisory_xact_lock(hashtext('ci_identity_keys'))")
        .execute(exec)
        .await?;
    Ok(())
}

pub async fn add_key(
    exec: impl PgExecutor<'_>,
    id: Uuid,
    public_key: &Value,
    (value, key_id): (&[u8], &str),
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO ci_identity_keys (id, public_key, value_enc, key_id) VALUES ($1, $2, $3, $4)",
        id,
        public_key,
        value,
        key_id
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn delete_keys(exec: impl PgExecutor<'_>, ids: &[Uuid]) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM ci_identity_keys WHERE id = ANY($1)", ids)
        .execute(exec)
        .await?;
    Ok(())
}

/// Lets the steps of a job ask for identities with this token.
pub async fn allow(exec: impl PgExecutor<'_>, job: Uuid, hash: &[u8]) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET identity_token_hash = $2 WHERE id = $1",
        job,
        hash
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// What an identity says about a job.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: Uuid,
    pub key: String,
    pub run_id: Uuid,
    pub run_number: i32,
    pub run_attempt: i32,
    pub workflow_name: String,
    pub workflow_path: String,
    pub commit_oid: String,
    pub ref_name: Vec<u8>,
    pub is_of_merge_request: bool,
    /// Whether it has claimed a work order.
    pub is_on_order: bool,
    /// The context `github` of the run.
    pub github: Value,
    pub repo_id: Uuid,
    pub repo: String,
    pub visibility: String,
    /// The account or organization.
    pub owner_id: Uuid,
    pub owner: String,
    pub actor_id: Option<Uuid>,
    pub actor: Option<String>,
}

/// The running job whose steps ask with this token. It ends with the
/// job's [own token](crate::ci_tasks::by_token).
pub async fn asking(exec: impl PgExecutor<'_>, hash: &[u8]) -> Result<Option<Job>, DbError> {
    let job = sqlx::query_as!(
        Job,
        r#"SELECT j.id, j.key, r.id AS run_id, r.number AS run_number, j.run_attempt,
             r.workflow_name, r.workflow_path, r.commit_oid, r.ref AS ref_name,
             r.mr_id IS NOT NULL AS "is_of_merge_request!",
             j.work_order_id IS NOT NULL AS "is_on_order!",
             coalesce(r.contexts->'github', '{}') AS "github!",
             p.id AS repo_id, p.name::text AS "repo!", p.visibility,
             coalesce(u.id, o.id) AS "owner_id!", n.name::text AS "owner!",
             a.id AS "actor_id?", an.name::text AS actor
         FROM ci_jobs j
         JOIN workflow_runs r ON r.id = j.run_id
         JOIN repositories p ON p.id = j.repo_id
         JOIN namespaces n ON n.id = p.namespace_id
         LEFT JOIN users u ON u.namespace_id = n.id
         LEFT JOIN organizations o ON o.namespace_id = n.id
         LEFT JOIN users a ON a.id = r.actor_id
         LEFT JOIN namespaces an ON an.id = a.namespace_id
         WHERE j.identity_token_hash = $1 AND j.state = 'running' AND j.trust = 'trusted'
           AND j.started_at > now() - make_interval(mins => j.timeout_minutes + 10)"#,
        hash
    );
    Ok(job.fetch_optional(exec).await?)
}

/// Keeps for whom a job has got an identity, unless it has `most` already.
pub async fn keep(
    exec: impl PgExecutor<'_>,
    (id, job): (Uuid, Uuid),
    audience: &str,
    most: i64,
) -> Result<bool, DbError> {
    let kept = sqlx::query!(
        "INSERT INTO ci_identities (id, job_id, audience) SELECT $1, $2, $3
         WHERE (SELECT count(*) FROM ci_identities WHERE job_id = $2) < $4",
        id,
        job,
        audience,
        most
    );
    Ok(kept.execute(exec).await?.rows_affected() > 0)
}
