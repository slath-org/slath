// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deleting a person's account: what blocks it, what it touches, and the
//! anonymization itself. The row stays, so everything the person wrote
//! keeps pointing at it and shows a deleted user.

use slath_core::ids::{MergeRequestId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// The repositories in the person's namespace (`ns/name`), apart from
/// those being deleted.
pub async fn owned_repos(exec: impl PgExecutor<'_>, user: UserId) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT n.name::text || '/' || r.name::text AS "name!"
             FROM repositories r JOIN users u ON u.namespace_id = r.namespace_id
             JOIN namespaces n ON n.id = r.namespace_id
            WHERE u.id = $1 AND r.state <> 'deleting'
            ORDER BY r.name LIMIT 1000"#,
        user.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// The organizations the person is the only owner of. While they can sign in,
/// owners who can't don't count.
pub async fn sole_owned_orgs(
    exec: impl PgExecutor<'_>,
    user: UserId,
) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT n.name::text AS "name!"
             FROM org_members m JOIN organizations o ON o.id = m.org_id
             JOIN namespaces n ON n.id = o.namespace_id
            WHERE m.user_id = $1 AND m.role = 'owner'
              AND NOT EXISTS (SELECT 1 FROM org_members x JOIN users xu ON xu.id = x.user_id
                               WHERE x.org_id = m.org_id AND x.role = 'owner' AND x.user_id <> $1
                                 AND (xu.state = 'active' OR xu.state = 'suspended' AND NOT EXISTS
                                      (SELECT 1 FROM users u WHERE u.id = $1 AND u.state = 'active')))
            ORDER BY n.name LIMIT 1000"#,
        user.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// The active site administrators, in a fixed order.
pub async fn active_admins(exec: impl PgExecutor<'_>) -> Result<Vec<UserId>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM users WHERE is_admin AND kind = 'human' AND state = 'active' ORDER BY id"
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(UserId::from_uuid)
    .collect())
}

/// Like [`active_admins`], and holds them until the transaction ends: of
/// two leaving at the same moment, the second sees that the first is gone.
pub async fn lock_active_admins(exec: impl PgExecutor<'_>) -> Result<Vec<UserId>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM users WHERE is_admin AND kind = 'human' AND state = 'active' ORDER BY id
            FOR NO KEY UPDATE"
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(UserId::from_uuid)
    .collect())
}

/// Open merge requests the person may answer for: their own, those they
/// took or accepted, their bots', and their work orders' bots'. The
/// accountable person is computed from these.
pub async fn accountable_candidates(
    exec: impl PgExecutor<'_>,
    user: UserId,
) -> Result<Vec<MergeRequestId>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT m.id FROM merge_requests m
          WHERE m.state = 'open'
            AND (m.author_id = $1 OR m.accountable_id = $1
                 OR m.author_id IN (SELECT id FROM users
                                     WHERE bot_owner_kind = 'user' AND bot_owner_id = $1)
                 OR EXISTS (SELECT 1 FROM work_orders o
                             WHERE o.repo_id = m.repo_id AND o.creator_id = $1
                               AND o.bot_id = m.author_id))
          ORDER BY m.created_at LIMIT 1000",
        user.as_uuid()
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(MergeRequestId::from_uuid)
    .collect())
}

/// Anonymizes a person's account: `deleted`, without profile, addresses,
/// password, second factors, sign-in links, sessions, tokens, keys,
/// memberships, or grants. The name stays reserved. Whether it changed.
pub async fn anonymize(tx: &mut sqlx::PgConnection, user: UserId) -> Result<bool, DbError> {
    let id = user.as_uuid();
    let done = sqlx::query!(
        "UPDATE users SET state = 'deleted', display_name = NULL, email = NULL,
                email_verified = false, password_hash = NULL, is_admin = false,
                mfa_required = false, timezone = NULL, updated_at = now()
          WHERE id = $1 AND kind = 'human' AND state <> 'deleted'",
        id
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !done {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM sessions WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM access_tokens WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM ssh_keys WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM totp_credentials WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM recovery_codes WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM webauthn_credentials WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM webauthn_ceremonies WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM oidc_identities WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM login_challenges WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM password_resets WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM email_verifications WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM user_emails WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM team_members WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM org_members WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM repo_collaborators WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM subscriptions WHERE user_id = $1", id)
        .execute(&mut *tx)
        .await?;
    Ok(true)
}
