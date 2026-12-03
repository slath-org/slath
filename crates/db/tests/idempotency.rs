// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stored idempotency results live for their 24 hours and no longer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use sqlx::PgPool;

async fn insert(pool: &PgPool, key: &str, age_hours: i32) {
    sqlx::query(
        "INSERT INTO idempotency_keys (principal_id, key, method, path, request_sha256, created_at)
         VALUES ($1, $2, 'POST', '/api/v1/repos', '\\x00', now() - make_interval(hours => $3))",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(key)
    .bind(age_hours)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn purge_deletes_only_keys_past_24_hours(pool: PgPool) {
    insert(&pool, "old", 25).await;
    insert(&pool, "older", 24 * 30).await;
    insert(&pool, "fresh", 23).await;
    assert_eq!(slath_db::idempotency::purge(&pool).await.unwrap(), 2);
    let left: Vec<String> = sqlx::query_scalar("SELECT key FROM idempotency_keys")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, ["fresh"]);
}
