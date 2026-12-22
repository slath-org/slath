// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Browser sessions (stored by the SHA-256 of the cookie value) and the
//! counters of sign-in attempts.

use slath_core::authz::{UserKind, UserState};
use slath_core::ids::UserId;
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthLevel {
    Password,
    Mfa,
    Passkey,
    Oidc,
}

impl AuthLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Mfa => "mfa",
            Self::Passkey => "passkey",
            Self::Oidc => "oidc",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "mfa" => Self::Mfa,
            "passkey" => Self::Passkey,
            "oidc" => Self::Oidc,
            _ => Self::Password,
        }
    }
}

/// A live session with what authorization needs about its user.
#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id_hash: Vec<u8>,
    pub user_id: UserId,
    pub user_name: String,
    pub user_kind: UserKind,
    pub user_state: UserState,
    pub is_admin: bool,
    /// The uploaded avatar's SHA-256, if any.
    pub avatar_sha256: Option<String>,
    /// The user's email address is confirmed (or they have none).
    pub email_confirmed: bool,
    pub theme: String,
    pub density: String,
    pub code_font_size: i16,
    /// `wysiwyg` or `source`.
    pub editor_mode: String,
    /// `unified` or `split`.
    pub diff_view: String,
    pub diff_ignore_whitespace: bool,
    /// Shortcuts of one key (without Ctrl or Cmd) work.
    pub single_key_shortcuts: bool,
    /// The IANA zone times are shown in; `None` is UTC.
    pub timezone: Option<String>,
    pub created_at: OffsetDateTime,
    pub last_seen_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub auth_level: AuthLevel,
    pub sudo_until: Option<OffsetDateTime>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

pub struct NewSession<'a> {
    pub id_hash: &'a [u8; 32],
    pub user_id: UserId,
    pub expires_at: OffsetDateTime,
    pub auth_level: AuthLevel,
    pub sudo_until: Option<OffsetDateTime>,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
}

pub async fn insert(exec: impl PgExecutor<'_>, s: &NewSession<'_>) -> Result<(), DbError> {
    let ua = s
        .user_agent
        .map(|u| u.chars().take(512).collect::<String>());
    sqlx::query!(
        "INSERT INTO sessions (id_hash, user_id, expires_at, auth_level, sudo_until, ip, user_agent)
         VALUES ($1, $2, $3, $4, $5, $6::text::inet, $7)",
        &s.id_hash[..],
        s.user_id.as_uuid(),
        s.expires_at,
        s.auth_level.as_str(),
        s.sudo_until,
        s.ip,
        ua,
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The session for a cookie hash if it exists and hasn't expired
/// (absolutely, or by being idle longer than `idle`).
pub async fn find(
    exec: impl PgExecutor<'_>,
    id_hash: &[u8; 32],
    idle: time::Duration,
) -> Result<Option<SessionRow>, DbError> {
    let row = sqlx::query!(
        r#"SELECT s.id_hash, s.user_id, n.name::text AS "user_name!", u.kind, u.state, u.is_admin,
                  u.avatar_blob_sha256, (u.email IS NULL OR u.email_verified) AS "email_confirmed!", u.theme,
                  u.density, u.code_font_size, u.editor_mode, u.diff_view, u.diff_ignore_whitespace,
                  u.single_key_shortcuts, u.timezone, s.created_at, s.last_seen_at, s.expires_at, s.auth_level, s.sudo_until,
                  host(s.ip) AS ip, s.user_agent
           FROM sessions s
           JOIN users u ON u.id = s.user_id
           JOIN namespaces n ON n.id = u.namespace_id
           WHERE s.id_hash = $1 AND s.expires_at > now() AND s.last_seen_at > now() - $2::interval"#,
        &id_hash[..],
        sqlx::postgres::types::PgInterval::try_from(idle).map_err(|_| DbError::Invalid("idle"))?,
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| SessionRow {
        id_hash: r.id_hash,
        user_id: UserId::from_uuid(r.user_id),
        user_name: r.user_name,
        user_kind: crate::users::kind(&r.kind),
        user_state: crate::users::state(&r.state),
        is_admin: r.is_admin,
        avatar_sha256: r.avatar_blob_sha256,
        email_confirmed: r.email_confirmed,
        theme: r.theme,
        density: r.density,
        code_font_size: r.code_font_size,
        editor_mode: r.editor_mode,
        diff_view: r.diff_view,
        diff_ignore_whitespace: r.diff_ignore_whitespace,
        single_key_shortcuts: r.single_key_shortcuts,
        timezone: r.timezone,
        created_at: r.created_at,
        last_seen_at: r.last_seen_at,
        expires_at: r.expires_at,
        auth_level: AuthLevel::parse(&r.auth_level),
        sudo_until: r.sudo_until,
        ip: r.ip,
        user_agent: r.user_agent,
    }))
}

/// Records activity at most once per minute.
pub async fn touch(exec: impl PgExecutor<'_>, id_hash: &[u8]) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE sessions SET last_seen_at = now()
         WHERE id_hash = $1 AND last_seen_at < now() - interval '1 minute'",
        id_hash
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn delete(exec: impl PgExecutor<'_>, id_hash: &[u8]) -> Result<bool, DbError> {
    let r = sqlx::query!("DELETE FROM sessions WHERE id_hash = $1", id_hash)
        .execute(exec)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// Deletes all sessions of a user, optionally keeping one.
pub async fn delete_all_for_user(
    exec: impl PgExecutor<'_>,
    user: UserId,
    keep: Option<&[u8]>,
) -> Result<u64, DbError> {
    let r = sqlx::query!(
        "DELETE FROM sessions WHERE user_id = $1 AND ($2::bytea IS NULL OR id_hash <> $2)",
        user.as_uuid(),
        keep
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected())
}

/// Removes expired sessions (periodic cleanup).
pub async fn purge_expired(
    exec: impl PgExecutor<'_>,
    idle: time::Duration,
) -> Result<u64, DbError> {
    let r = sqlx::query!(
        "DELETE FROM sessions WHERE expires_at <= now() OR last_seen_at <= now() - $1::interval",
        sqlx::postgres::types::PgInterval::try_from(idle).map_err(|_| DbError::Invalid("idle"))?,
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected())
}

/// Start of the 15-minute window containing now.
const WINDOW: &str = "15 minutes";

/// An attempt to sign in (or to do something else with a limit) that was
/// counted before anything was checked.
#[derive(Debug)]
#[must_use = "a success takes its attempt back"]
pub struct Attempt {
    keys: Vec<String>,
    window: OffsetDateTime,
    /// What the first key's counter says with this attempt.
    pub count: i32,
}

/// Counts an attempt for each key and says whether all of them allow it:
/// `limits` has the most attempts for each. `None` if one doesn't; then it
/// counts for none. The attempt counts in the statement that reads the
/// counter, so of attempts at the same moment no more pass than allowed.
pub async fn begin_attempt(
    pool: &sqlx::PgPool,
    limits: &[(String, i32)],
) -> Result<Option<Attempt>, DbError> {
    let keys: Vec<String> = limits.iter().map(|(k, _)| k.clone()).collect();
    // In the order of the keys, like taking back, so that two attempts
    // never wait for each other.
    let rows = sqlx::query!(
        r#"INSERT INTO login_attempts (key, window_start, count)
           SELECT k, date_bin($2::text::interval, now(), 'epoch'), 1
           FROM unnest($1::text[]) AS k ORDER BY k
           ON CONFLICT (key, window_start) DO UPDATE SET count = login_attempts.count + 1
           RETURNING key, window_start, count"#,
        &keys,
        WINDOW,
    )
    .fetch_all(pool)
    .await?;
    let count = |key: &str| rows.iter().find(|r| r.key == key).map_or(0, |r| r.count);
    let attempt = Attempt {
        count: keys.first().map_or(0, |k| count(k)),
        window: rows
            .first()
            .map_or(OffsetDateTime::UNIX_EPOCH, |r| r.window_start),
        keys,
    };
    if limits.iter().all(|(k, max)| count(k) <= *max) {
        return Ok(Some(attempt));
    }
    attempt.take_back(pool).await?;
    Ok(None)
}

impl Attempt {
    /// Uncounts this attempt, and no other: it succeeded, or never got to
    /// a check.
    pub async fn take_back(self, pool: &sqlx::PgPool) -> Result<(), DbError> {
        sqlx::query!(
            "WITH k AS (SELECT key, window_start FROM login_attempts
                        WHERE key = ANY($1) AND window_start = $2 ORDER BY key FOR UPDATE)
             UPDATE login_attempts a SET count = a.count - 1 FROM k
             WHERE a.key = k.key AND a.window_start = k.window_start AND a.count > 0",
            &self.keys,
            self.window,
        )
        .execute(pool)
        .await?;
        Ok(())
    }
}

/// Removes counters of past windows.
pub async fn purge_attempts(exec: impl PgExecutor<'_>) -> Result<u64, DbError> {
    let r =
        sqlx::query!("DELETE FROM login_attempts WHERE window_start < now() - interval '1 hour'")
            .execute(exec)
            .await?;
    Ok(r.rows_affected())
}

/// One session in a user's session list.
#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub id_hash: Vec<u8>,
    pub created_at: OffsetDateTime,
    pub last_seen_at: OffsetDateTime,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

/// The user's live sessions, most recently used first.
pub async fn list_for_user(
    exec: impl PgExecutor<'_>,
    user: UserId,
    idle: time::Duration,
) -> Result<Vec<SessionSummary>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT id_hash, created_at, last_seen_at, host(ip) AS ip, user_agent FROM sessions
           WHERE user_id = $1 AND expires_at > now() AND last_seen_at > now() - $2::interval
           ORDER BY last_seen_at DESC LIMIT 200"#,
        user.as_uuid(),
        sqlx::postgres::types::PgInterval::try_from(idle).map_err(|_| DbError::Invalid("idle"))?,
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| SessionSummary {
            id_hash: r.id_hash,
            created_at: r.created_at,
            last_seen_at: r.last_seen_at,
            ip: r.ip,
            user_agent: r.user_agent,
        })
        .collect())
}

/// Deletes one of the user's own sessions.
pub async fn delete_for_user(
    exec: impl PgExecutor<'_>,
    user: UserId,
    id_hash: &[u8],
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "DELETE FROM sessions WHERE user_id = $1 AND id_hash = $2",
        user.as_uuid(),
        id_hash
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// Starts (or extends) sudo mode for a session.
pub async fn set_sudo(
    exec: impl PgExecutor<'_>,
    id_hash: &[u8],
    until: OffsetDateTime,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE sessions SET sudo_until = $2 WHERE id_hash = $1",
        id_hash,
        until
    )
    .execute(exec)
    .await?;
    Ok(())
}
