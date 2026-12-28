// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What accounts have made within a day while they're new.

use slath_core::ids::UserId;
use sqlx::{PgExecutor, PgPool};
use time::OffsetDateTime;

use crate::DbError;

/// How an account came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MadeBy {
    Admin,
    Invite,
    /// The first sign-in through a provider that only known people can use.
    Provider,
    /// A stranger.
    Open,
}

impl MadeBy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Invite => "invite",
            Self::Provider => "provider",
            Self::Open => "open",
        }
    }
}

/// What's counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// An issue or a merge request.
    Item,
    Comment,
    Repository,
}

impl Made {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Item => "item",
            Self::Comment => "comment",
            Self::Repository => "repository",
        }
    }
}

/// The person an account belongs to, themselves or the owner of a bot, and
/// when their account was made, if a stranger made it after `since`.
pub async fn stranger(
    exec: impl PgExecutor<'_>,
    account: UserId,
    since: OffsetDateTime,
) -> Result<Option<(UserId, OffsetDateTime)>, DbError> {
    let row = sqlx::query!(
        "SELECT p.id, p.created_at
         FROM users u
         JOIN users p ON p.id = CASE WHEN u.kind <> 'bot' THEN u.id
                                     WHEN u.bot_owner_kind = 'user' THEN u.bot_owner_id END
         WHERE u.id = $1 AND p.made_by = 'open' AND p.created_at > $2 AND NOT p.is_admin",
        account.as_uuid(),
        since
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| (UserId::from_uuid(r.id), r.created_at)))
}

/// Counts one more, unless that would be more than `most` within a day. Then
/// the inner error says when the oldest of those was made, or nothing if
/// none is allowed at all.
pub async fn count_one(
    pool: &PgPool,
    person: UserId,
    made: Made,
    most: i64,
) -> Result<Result<(), Option<OffsetDateTime>>, DbError> {
    let mut tx = pool.begin().await?;
    // One after the other, so that requests sent together can't all pass.
    sqlx::query!(
        "SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE",
        person.as_uuid()
    )
    .fetch_optional(&mut *tx)
    .await?;
    if most <= 0 {
        return Ok(Err(None));
    }
    let nth = sqlx::query_scalar!(
        "SELECT at FROM new_account_use
             WHERE user_id = $1 AND made = $2 AND at > now() - interval '1 day'
             ORDER BY at DESC OFFSET $3 LIMIT 1",
        person.as_uuid(),
        made.as_str(),
        most - 1
    )
    .fetch_optional(&mut *tx)
    .await?;
    if nth.is_some() {
        return Ok(Err(nth));
    }
    sqlx::query!(
        "INSERT INTO new_account_use (user_id, made) VALUES ($1, $2)",
        person.as_uuid(),
        made.as_str()
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// Deletes what no longer counts.
pub async fn forget(exec: impl PgExecutor<'_>) -> Result<u64, DbError> {
    let old = sqlx::query!("DELETE FROM new_account_use WHERE at < now() - interval '1 day'");
    Ok(old.execute(exec).await?.rows_affected())
}
