// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Personal access tokens: creation (shown once), listing, revocation, and
//! authenticating requests that present one.

use slath_auth::token;
use slath_core::Secret;
use slath_core::authz::{Credential, Scope, Subject, UserKind, UserState};
use slath_core::credential::CredentialKind;
use slath_core::ids::{RepoId, TokenId, UserId};
use time::OffsetDateTime;

use crate::Services;
use crate::error::{FieldError, Result, ServiceError};
use crate::sessions::Session;

/// Expiry choices offered when creating a token, in days (`None` = never).
pub const EXPIRY_CHOICES: &[Option<u32>] = &[Some(7), Some(30), Some(90), Some(365), None];
/// The default expiry in the UI.
pub const DEFAULT_EXPIRY_DAYS: u32 = 90;

pub struct NewToken {
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_in_days: Option<u32>,
    /// `None`: every repository the user can access.
    pub repo_ids: Option<Vec<RepoId>>,
}

/// A token as its owner sees it (never the secret).
#[derive(Debug, Clone)]
pub struct TokenInfo {
    pub id: TokenId,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<Scope>,
    pub repo_ids: Option<Vec<RepoId>>,
    pub expires_at: Option<OffsetDateTime>,
    pub last_used_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub revoked: bool,
    pub expired: bool,
}

/// A request authenticated by a token.
#[derive(Debug, Clone)]
pub struct TokenAuth {
    pub subject: Subject,
    pub user_id: UserId,
    pub token_id: TokenId,
}

fn parse_scopes(raw: &[String]) -> Vec<Scope> {
    raw.iter().filter_map(|s| s.parse().ok()).collect()
}

impl Services {
    /// Creates a token for the session's user (sudo mode). Returns the token
    /// itself, which is shown once and never stored.
    pub async fn create_token(
        &self,
        session: &Session,
        t: NewToken,
    ) -> Result<(Secret<String>, TokenId)> {
        self.require_sudo(session)?;
        let mut errors = Vec::new();
        let name = t.name.trim();
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            errors.push(FieldError::new(
                "name",
                "invalid",
                "Enter a name of 1 to 100 characters.",
            ));
        }
        let mut scopes: Vec<Scope> = Vec::new();
        for raw in &t.scopes {
            match raw.parse::<Scope>() {
                Ok(s) if !scopes.contains(&s) => scopes.push(s),
                Ok(_) => {}
                Err(_) => errors.push(FieldError::new(
                    "scopes",
                    "unknown",
                    format!("Unknown scope {raw:?}."),
                )),
            }
        }
        if scopes.is_empty() {
            errors.push(FieldError::new(
                "scopes",
                "required",
                "Choose at least one scope.",
            ));
        }
        if scopes.contains(&Scope::WorkOrdersClaim) {
            errors.push(FieldError::new(
                "scopes",
                "bots_only",
                "Only bot tokens can claim work orders.",
            ));
        }
        if scopes.contains(&Scope::Admin) && !session.row.is_admin {
            errors.push(FieldError::new(
                "scopes",
                "admin_only",
                "Only site administrators can create admin tokens.",
            ));
        }
        if !EXPIRY_CHOICES.contains(&t.expires_in_days) {
            errors.push(FieldError::new(
                "expires",
                "invalid",
                "Choose one of the offered expiry periods.",
            ));
        }
        if !errors.is_empty() {
            return Err(ServiceError::Invalid(errors));
        }
        let expires_at = t
            .expires_in_days
            .map(|d| OffsetDateTime::now_utc() + time::Duration::days(i64::from(d)));
        self.store_token(
            &session.subject,
            session.user_id(),
            CredentialKind::PersonalAccessToken,
            name,
            scopes,
            t.repo_ids.as_deref(),
            expires_at,
        )
        .await
    }

    /// Stores a new token of `kind` for `user` and returns it (validated
    /// and authorized by the caller). Audited as the subject's action.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn store_token(
        &self,
        subject: &Subject,
        user: UserId,
        kind: CredentialKind,
        name: &str,
        mut scopes: Vec<Scope>,
        repo_ids: Option<&[RepoId]>,
        expires_at: Option<OffsetDateTime>,
    ) -> Result<(Secret<String>, TokenId)> {
        scopes.sort();
        let secret = token::new_credential(kind).map_err(ServiceError::internal)?;
        let id = TokenId::new();
        let scope_strings: Vec<String> = scopes.iter().map(|s| s.as_str().to_owned()).collect();
        slath_db::tokens::insert(
            &self.pool,
            &slath_db::tokens::NewToken {
                id,
                user_id: user,
                name,
                prefix: &token::pat_display_prefix(secret.expose()),
                hash: &token::storage_hash(secret.expose()),
                scopes: &scope_strings,
                repo_ids,
                expires_at,
            },
        )
        .await?;
        self.audit(
            subject,
            "token.create",
            crate::audit::Target::new("token", Some(*id.as_uuid())),
            serde_json::json!({
                "user": user.to_string(),
                "name": name,
                "scopes": scope_strings,
                "expires_at": expires_at.map(|e| e.unix_timestamp()),
            }),
        )
        .await;
        Ok((secret, id))
    }

    /// The user's tokens. Needs a session, or a token with `user:read`.
    pub async fn list_tokens(&self, subject: &Subject) -> Result<Vec<TokenInfo>> {
        let user = user_with_scope(subject, Scope::UserRead)?;
        self.tokens_of(user).await
    }

    /// The tokens of `user`'s account (the subject is authorized already).
    pub(crate) async fn tokens_of(&self, user: UserId) -> Result<Vec<TokenInfo>> {
        let now = OffsetDateTime::now_utc();
        Ok(slath_db::tokens::list_for_user(&self.pool, user)
            .await?
            .into_iter()
            .map(|r| TokenInfo {
                id: r.id,
                scopes: parse_scopes(&r.scopes),
                expired: r.expires_at.is_some_and(|e| e <= now),
                revoked: r.revoked_at.is_some(),
                name: r.name,
                prefix: r.prefix,
                repo_ids: r.repo_ids,
                expires_at: r.expires_at,
                last_used_at: r.last_used_at,
                created_at: r.created_at,
            })
            .collect())
    }

    /// Revokes one of the user's tokens. Other users' tokens are "not found".
    pub async fn revoke_token(&self, subject: &Subject, id: TokenId) -> Result<()> {
        let user = user_with_scope(subject, Scope::UserWrite)?;
        self.revoke_token_of(subject, user, id).await
    }

    /// Revokes a token of `user`'s account (the subject is authorized already).
    pub(crate) async fn revoke_token_of(
        &self,
        subject: &Subject,
        user: UserId,
        id: TokenId,
    ) -> Result<()> {
        if slath_db::tokens::revoke(&self.pool, user, id).await? {
            self.audit(
                subject,
                "token.revoke",
                crate::audit::Target::new("token", Some(*id.as_uuid())),
                serde_json::json!({}),
            )
            .await;
            Ok(())
        } else {
            Err(ServiceError::NotFound)
        }
    }

    /// Authenticates a bearer token. Unknown, malformed, revoked, and expired
    /// tokens and tokens of inactive users all give `None`. A token whose
    /// prefix or checksum is wrong is rejected before any database lookup.
    pub async fn authenticate_token(&self, raw: &str) -> Result<Option<TokenAuth>> {
        if token::token_kind(raw) == Some(CredentialKind::TaskToken) {
            return self.authenticate_task_token(raw).await;
        }
        let Some(kind @ (CredentialKind::PersonalAccessToken | CredentialKind::BotToken)) =
            token::token_kind(raw)
        else {
            return Ok(None);
        };
        let Some(row) =
            slath_db::tokens::find_active(&self.pool, &token::storage_hash(raw)).await?
        else {
            return Ok(None);
        };
        let Some(user) = slath_db::users::get(&self.pool, row.user_id).await? else {
            return Ok(None);
        };
        // A bot's token authenticates only the bot, a person's only them.
        let bot_token = kind == CredentialKind::BotToken;
        if user.state != UserState::Active || bot_token != (user.kind == UserKind::Bot) {
            return Ok(None);
        }
        // A frozen bot's tokens fail like invalid ones, and stay valid.
        if self.bot_frozen(user.id, user.kind).await? {
            return Ok(None);
        }
        if row
            .last_used_at
            .is_none_or(|t| OffsetDateTime::now_utc() - t > time::Duration::minutes(1))
        {
            slath_db::tokens::touch(&self.pool, row.id).await?;
        }
        let mut scopes = parse_scopes(&row.scopes);
        // A work-orders-only bot's own tokens read and claim, nothing more.
        if bot_token && slath_db::bots::work_orders_only(&self.pool, user.id).await? {
            scopes = scopes
                .into_iter()
                .filter_map(|s| match s {
                    Scope::RepoWrite => Some(Scope::RepoRead),
                    Scope::RepoRead | Scope::UserRead | Scope::WorkOrdersClaim => Some(s),
                    _ => None,
                })
                .collect();
            scopes.dedup();
        }
        // Site-admin power through a token needs the admin scope (and,
        // with require_mfa_for_admins, an account with a second factor).
        let is_site_admin = user.is_admin
            && scopes.contains(&Scope::Admin)
            && self.admin_mfa_satisfied(user.id, None).await?;
        Ok(Some(TokenAuth {
            subject: Subject::User {
                id: user.id,
                kind: user.kind,
                state: user.state,
                is_site_admin,
                credential: Credential::Token {
                    id: row.id,
                    scopes,
                    repo_ids: row.repo_ids,
                },
            },
            user_id: user.id,
            token_id: row.id,
        }))
    }

    /// Authenticates a work order's task token: unrevoked, unexpired, its
    /// order open and within its time, and its bot active and not frozen.
    /// The subject is the bot, confined to the order.
    async fn authenticate_task_token(&self, raw: &str) -> Result<Option<TokenAuth>> {
        let Some(t) =
            slath_db::work_orders::find_task_token(&self.pool, &token::storage_hash(raw)).await?
        else {
            return Ok(None);
        };
        let Some(bot) = slath_db::users::get(&self.pool, t.bot_id).await? else {
            return Ok(None);
        };
        if bot.state != UserState::Active || bot.kind != UserKind::Bot {
            return Ok(None);
        }
        // While a freeze covers the bot, its orders are paused.
        if self.bot_frozen(bot.id, bot.kind).await? {
            return Ok(None);
        }
        // An order whose bot or delegating person lost the access it needs
        // ends now, before the token does anything.
        match slath_db::work_orders::get_by_id(&self.pool, t.order_id).await? {
            Some(o) if self.order_goes_on(&o).await? => {}
            _ => return Ok(None),
        }
        if t.last_used_at
            .is_none_or(|u| OffsetDateTime::now_utc() - u > time::Duration::minutes(1))
        {
            slath_db::work_orders::touch_task_token(&self.pool, t.id).await?;
        }
        Ok(Some(TokenAuth {
            subject: Subject::User {
                id: bot.id,
                kind: bot.kind,
                state: bot.state,
                is_site_admin: false,
                credential: Credential::Task {
                    id: t.id,
                    order_id: t.order_id,
                    repo_id: t.repo_id,
                },
            },
            user_id: bot.id,
            token_id: TokenId::from_uuid(t.id),
        }))
    }
}

/// The acting user if the subject may act on their own account with `scope`:
/// sessions always, tokens only with the scope.
/// The user behind `subject` if it may act with `scope`: a session, or a
/// token whose scopes imply it.
pub fn user_with_scope(subject: &Subject, scope: Scope) -> Result<UserId> {
    match subject {
        Subject::User {
            id,
            state: UserState::Active,
            credential,
            ..
        } => match credential {
            Credential::Session => Ok(*id),
            // SSH keys authenticate Git transport only, never account actions.
            Credential::SshKey { .. } => Err(ServiceError::Forbidden),
            Credential::Token { scopes, .. } if scopes.iter().any(|s| s.implies(scope)) => Ok(*id),
            Credential::Token { .. } => Err(ServiceError::Forbidden),
            // A task token acts only within its work order.
            Credential::Task { .. } => Err(ServiceError::Forbidden),
        },
        Subject::User { .. } | Subject::Anonymous => Err(ServiceError::Unauthenticated),
        // A deploy key belongs to a repository, not to an account.
        Subject::DeployKey { .. } => Err(ServiceError::Forbidden),
        Subject::System => Err(ServiceError::NotFound),
    }
}
