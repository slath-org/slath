// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Users and their namespaces.

use slath_core::authz::{UserKind, UserState};
use slath_core::ids::{NamespaceId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// Fields of a new human account.
#[derive(Debug)]
pub struct NewUser<'a> {
    pub name: &'a str,
    pub email: Option<&'a str>,
    pub email_verified: bool,
    pub display_name: Option<&'a str>,
    /// PHC string; `None` for accounts that can't sign in with a password.
    pub password_hash: Option<&'a str>,
    pub is_admin: bool,
    pub made_by: crate::new_accounts::MadeBy,
}

/// A user as most of the application sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub namespace_id: NamespaceId,
    pub name: String,
    pub kind: UserKind,
    pub state: UserState,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub is_admin: bool,
    pub theme: String,
    pub created_at: OffsetDateTime,
}

/// What sign-in needs: the user plus the password hash.
#[derive(Debug)]
pub struct LoginRecord {
    pub user: User,
    pub password_hash: Option<String>,
}

pub(crate) fn kind(s: &str) -> UserKind {
    if s == "bot" {
        UserKind::Bot
    } else {
        UserKind::Human
    }
}

pub(crate) fn state(s: &str) -> UserState {
    match s {
        "active" => UserState::Active,
        "suspended" => UserState::Suspended,
        _ => UserState::Deleted,
    }
}

/// Creates the namespace and the user in one statement sequence; run it in a
/// transaction. A taken name (case-insensitive, users and orgs share the
/// namespace table) or a reserved name fails with [`DbError::Conflict`].
pub async fn create(tx: &mut sqlx::PgConnection, u: &NewUser<'_>) -> Result<UserId, DbError> {
    let reserved: bool = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM reserved_names WHERE name = $1::citext) AS "r!""#,
        u.name
    )
    .fetch_one(&mut *tx)
    .await?;
    if reserved {
        return Err(DbError::Conflict("name"));
    }
    let ns = NamespaceId::new();
    let id = UserId::new();
    sqlx::query!(
        "INSERT INTO namespaces (id, name, kind) VALUES ($1, $2, 'user')",
        ns.as_uuid(),
        u.name
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| DbError::from_unique(e, "name"))?;
    sqlx::query!(
        "INSERT INTO users (id, namespace_id, display_name, email, email_verified, password_hash,
                            is_admin, made_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id.as_uuid(),
        ns.as_uuid(),
        u.display_name,
        u.email,
        u.email_verified,
        u.password_hash,
        u.is_admin,
        u.made_by.as_str(),
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| DbError::from_unique(e, "email"))?;
    Ok(id)
}

/// Number of accounts (any state); 0 means a fresh instance.
pub async fn count(exec: impl PgExecutor<'_>) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM users"#)
        .fetch_one(exec)
        .await?)
}

/// Looks up an account for sign-in by name (case-insensitive).
pub async fn find_for_login(
    exec: impl PgExecutor<'_>,
    name: &str,
) -> Result<Option<LoginRecord>, DbError> {
    let row = sqlx::query!(
        r#"SELECT u.id, u.namespace_id, n.name::text AS "name!", u.kind, u.state, u.display_name,
                  u.email::text AS email, u.is_admin, u.theme, u.created_at, u.password_hash
           FROM users u JOIN namespaces n ON n.id = u.namespace_id
           WHERE n.name = $1::citext"#,
        name
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| LoginRecord {
        user: User {
            id: UserId::from_uuid(r.id),
            namespace_id: NamespaceId::from_uuid(r.namespace_id),
            name: r.name,
            kind: kind(&r.kind),
            state: state(&r.state),
            display_name: r.display_name,
            email: r.email,
            is_admin: r.is_admin,
            theme: r.theme,
            created_at: r.created_at,
        },
        password_hash: r.password_hash,
    }))
}

/// Loads a user by ID.
pub async fn get(exec: impl PgExecutor<'_>, id: UserId) -> Result<Option<User>, DbError> {
    let row = sqlx::query!(
        r#"SELECT u.id, u.namespace_id, n.name::text AS "name!", u.kind, u.state, u.display_name,
                  u.email::text AS email, u.is_admin, u.theme, u.created_at
           FROM users u JOIN namespaces n ON n.id = u.namespace_id
           WHERE u.id = $1"#,
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| User {
        id: UserId::from_uuid(r.id),
        namespace_id: NamespaceId::from_uuid(r.namespace_id),
        name: r.name,
        kind: kind(&r.kind),
        state: state(&r.state),
        display_name: r.display_name,
        email: r.email,
        is_admin: r.is_admin,
        theme: r.theme,
        created_at: r.created_at,
    }))
}

/// Replaces the password hash (rehash on login, password change).
/// Holds the account until the transaction ends, so changes that depend on
/// what else it has happen one after the other.
pub async fn lock(exec: impl PgExecutor<'_>, id: UserId) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE",
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(())
}

pub async fn set_password_hash(
    exec: impl PgExecutor<'_>,
    id: UserId,
    phc: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET password_hash = $2, updated_at = now() WHERE id = $1 AND kind = 'human'",
        id.as_uuid(),
        phc
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Updates the profile fields a user edits themselves.
pub async fn update_profile(
    exec: impl PgExecutor<'_>,
    id: UserId,
    display_name: Option<&str>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET display_name = $2, updated_at = now() WHERE id = $1",
        id.as_uuid(),
        display_name
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The stored password hash of a user.
pub async fn password_hash(
    exec: impl PgExecutor<'_>,
    id: UserId,
) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT password_hash FROM users WHERE id = $1",
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .flatten())
}

/// Looks up a user by name (case-insensitive).
pub async fn get_by_name(exec: impl PgExecutor<'_>, name: &str) -> Result<Option<User>, DbError> {
    Ok(find_for_login(exec, name).await?.map(|r| r.user))
}

/// A user row for administrators.
#[derive(Debug, Clone)]
pub struct AdminUser {
    pub user: User,
    pub email_verified: bool,
}

/// All users, by name.
pub async fn list_all(
    exec: impl PgExecutor<'_>,
    offset: i64,
    limit: i64,
) -> Result<Vec<User>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT u.id, u.namespace_id, n.name::text AS "name!", u.kind, u.state, u.display_name,
                  u.email::text AS email, u.is_admin, u.theme, u.created_at
           FROM users u JOIN namespaces n ON n.id = u.namespace_id
           ORDER BY lower(n.name::text) OFFSET $1 LIMIT $2"#,
        offset,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| User {
            id: UserId::from_uuid(r.id),
            namespace_id: NamespaceId::from_uuid(r.namespace_id),
            name: r.name,
            kind: kind(&r.kind),
            state: state(&r.state),
            display_name: r.display_name,
            email: r.email,
            is_admin: r.is_admin,
            theme: r.theme,
            created_at: r.created_at,
        })
        .collect())
}

pub async fn set_state(exec: impl PgExecutor<'_>, id: UserId, active: bool) -> Result<(), DbError> {
    let s = if active { "active" } else { "suspended" };
    sqlx::query!(
        "UPDATE users SET state = $2, suspended_with_owner = false, updated_at = now(),
             stopped_at = CASE WHEN $2 = 'active' THEN NULL ELSE stopped_at END,
             stopped_by = CASE WHEN $2 = 'active' THEN NULL ELSE stopped_by END
         WHERE id = $1 AND state <> 'deleted'",
        id.as_uuid(),
        s
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn set_admin(exec: impl PgExecutor<'_>, id: UserId, admin: bool) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET is_admin = $2, updated_at = now() WHERE id = $1 AND kind = 'human'",
        id.as_uuid(),
        admin
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The one person a bot answers to: its owning user, or the only owner of
/// its owning organization. `None` for people, and for bots of an
/// organization with several owners (or none).
pub async fn bot_sole_person(
    exec: impl PgExecutor<'_>,
    id: UserId,
) -> Result<Option<UserId>, DbError> {
    let person = sqlx::query_scalar!(
        r#"SELECT CASE WHEN u.bot_owner_kind = 'user' THEN u.bot_owner_id
                  ELSE (SELECT CASE WHEN count(*) = 1 THEN (array_agg(m.user_id))[1] END
                          FROM org_members m WHERE m.org_id = u.bot_owner_id AND m.role = 'owner')
                  END AS person
             FROM users u WHERE u.id = $1 AND u.kind = 'bot'"#,
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .flatten();
    Ok(person.map(UserId::from_uuid))
}

/// Saves a user's appearance settings.
/// The Markdown editor mode (`wysiwyg` or `source`).
/// The user that owns a bot account, if `id` is a bot owned by a user.
pub async fn bot_owner_user(
    exec: impl PgExecutor<'_>,
    id: UserId,
) -> Result<Option<UserId>, DbError> {
    let owner = sqlx::query_scalar!(
        "SELECT bot_owner_id FROM users WHERE id = $1 AND kind = 'bot' AND bot_owner_kind = 'user'",
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .flatten();
    Ok(owner.map(UserId::from_uuid))
}

/// The IANA zone the user reads times in; `None` is UTC.
pub async fn timezone(exec: impl PgExecutor<'_>, id: UserId) -> Result<Option<String>, DbError> {
    Ok(
        sqlx::query_scalar!("SELECT timezone FROM users WHERE id = $1", id.as_uuid())
            .fetch_optional(exec)
            .await?
            .flatten(),
    )
}

/// Saves the zone the user reads times in (`None`: UTC).
pub async fn set_timezone(
    exec: impl PgExecutor<'_>,
    id: UserId,
    zone: Option<&str>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET timezone = $2, updated_at = now() WHERE id = $1",
        id.as_uuid(),
        zone
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Saves how the user likes diffs shown.
pub async fn set_diff_preferences(
    exec: impl PgExecutor<'_>,
    id: UserId,
    view: &str,
    ignore_whitespace: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET diff_view = $2, diff_ignore_whitespace = $3, updated_at = now() WHERE id = $1",
        id.as_uuid(),
        view,
        ignore_whitespace
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Saves whether shortcuts of one key work for the user.
pub async fn set_single_key_shortcuts(
    exec: impl PgExecutor<'_>,
    id: UserId,
    on: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET single_key_shortcuts = $2, updated_at = now() WHERE id = $1",
        id.as_uuid(),
        on
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn set_editor_mode(
    exec: impl PgExecutor<'_>,
    id: UserId,
    mode: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET editor_mode = $2, updated_at = now() WHERE id = $1",
        id.as_uuid(),
        mode
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn set_appearance(
    exec: impl PgExecutor<'_>,
    id: UserId,
    theme: &str,
    density: &str,
    code_font_size: i16,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET theme = $2, density = $3, code_font_size = $4, updated_at = now()
         WHERE id = $1",
        id.as_uuid(),
        theme,
        density,
        code_font_size
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A user's tool setting (`git`, `jj`, or `None` for automatic) and the
/// tool their recent pushes came from.
pub async fn vcs_tools(
    exec: impl PgExecutor<'_>,
    user: UserId,
) -> Result<(Option<String>, Option<String>), DbError> {
    let r = sqlx::query!(
        "SELECT vcs_tool, pushed_tool FROM users WHERE id = $1",
        user.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(r.map_or((None, None), |r| (r.vcs_tool, r.pushed_tool)))
}

/// Sets a user's tool (`None`: automatic).
pub async fn set_vcs_tool(
    exec: impl PgExecutor<'_>,
    user: UserId,
    tool: Option<&str>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET vcs_tool = $2 WHERE id = $1",
        user.as_uuid(),
        tool
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Records the tool a user's latest push came from.
pub async fn set_pushed_tool(
    exec: impl PgExecutor<'_>,
    user: UserId,
    tool: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE users SET pushed_tool = $2 WHERE id = $1 AND pushed_tool IS DISTINCT FROM $2",
        user.as_uuid(),
        tool
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The accounts whose confirmed address (primary or another) is one of
/// `emails`: (address in lower case, account name, whether it's a bot).
/// Deleted accounts never match.
pub async fn names_by_confirmed_email(
    exec: impl PgExecutor<'_>,
    emails: &[String],
) -> Result<Vec<(String, String, bool)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT lower(e.email::text) AS "email!", n.name::text AS "name!", u.kind = 'bot' AS "bot!"
           FROM (SELECT id AS user_id, email FROM users WHERE email_verified
                 UNION ALL
                 SELECT user_id, email FROM user_emails WHERE verified) e
           JOIN users u ON u.id = e.user_id
           JOIN namespaces n ON n.id = u.namespace_id
           WHERE u.state <> 'deleted' AND e.email = ANY($1::text[]::citext[])"#,
        emails
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.email, r.name, r.bot)).collect())
}

/// Of `names` (lower case), the ones that are accounts that aren't
/// deleted, as each account spells its name, and whether it's a bot.
pub async fn existing_names(
    exec: impl PgExecutor<'_>,
    names: &[String],
) -> Result<Vec<(String, bool)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT n.name::text AS "name!", u.kind = 'bot' AS "bot!"
           FROM users u JOIN namespaces n ON n.id = u.namespace_id
           WHERE u.state <> 'deleted' AND lower(n.name::text) = ANY($1::text[])"#,
        names
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.name, r.bot)).collect())
}
