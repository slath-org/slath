// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The keys that sign the identities of CI jobs.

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
