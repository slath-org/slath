// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Site administration. Everything here is for active site administrators
//! with a browser session; everyone else gets "not found". Changes need
//! sudo mode and are audited.

use slath_core::authz::{Credential, Subject, UserKind, UserState};
use slath_core::ids::UserId;
use slath_db::orgs::NamespaceKind;

use crate::Services;
use crate::audit::Target;
use crate::error::{Result, ServiceError};

/// Instance health for the admin page.
#[derive(Debug, Clone)]
pub struct Health {
    pub git_version: Result<String, String>,
    pub schema: i32,
    pub required_schema: i32,
    pub jobs: Vec<(String, String, i64)>,
}

impl Services {
    /// Fails with "not found" unless the subject is an active site
    /// administrator signed in with a browser session.
    pub fn require_site_admin(&self, subject: &Subject) -> Result<()> {
        match subject {
            Subject::User {
                is_site_admin: true,
                state: UserState::Active,
                credential: Credential::Session,
                ..
            } => Ok(()),
            _ => Err(ServiceError::NotFound),
        }
    }

    async fn admin_target(&self, name: &str) -> Result<UserId> {
        match slath_db::orgs::resolve_namespace(&self.pool, name).await? {
            Some((_, _, NamespaceKind::User(u))) => Ok(u),
            _ => Err(ServiceError::NotFound),
        }
    }

    fn not_self(subject: &Subject, target: UserId) -> Result<()> {
        if matches!(subject, Subject::User { id, .. } if *id == target) {
            return Err(ServiceError::conflict(
                "You can’t change this for your own account.".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn admin_users(
        &self,
        subject: &Subject,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<slath_db::users::User>> {
        self.require_site_admin(subject)?;
        Ok(slath_db::users::list_all(&self.pool, offset as i64, limit as i64).await?)
    }

    /// Holds every active administrator, and fails unless `subject` still is
    /// one: of two who take it from each other at the same moment, one stays.
    async fn still_admin(tx: &mut sqlx::PgConnection, subject: &Subject) -> Result<()> {
        let admins = slath_db::account_deletion::lock_active_admins(tx).await?;
        match subject {
            Subject::User { id, .. } if admins.contains(id) => Ok(()),
            _ => Err(ServiceError::NotFound),
        }
    }

    /// Suspends or reactivates a user. Suspension signs out all sessions and
    /// revokes all tokens at once.
    pub async fn admin_set_suspended(
        &self,
        subject: &Subject,
        sudo: bool,
        name: &str,
        suspended: bool,
    ) -> Result<()> {
        self.require_site_admin(subject)?;
        if !sudo {
            return Err(ServiceError::SudoRequired);
        }
        let user = self.admin_target(name).await?;
        Self::not_self(subject, user)?;
        // A bot can't be active while the person who owns it isn't.
        if !suspended
            && let Some(owner) = slath_db::users::bot_owner_user(&self.pool, user).await?
            && slath_db::users::get(&self.pool, owner)
                .await?
                .is_none_or(|o| o.state != UserState::Active)
        {
            return Err(ServiceError::conflict(
                "This bot’s owner is suspended; reactivate the owner first.".to_owned(),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        Self::still_admin(&mut tx, subject).await?;
        slath_db::users::set_state(&mut *tx, user, !suspended).await?;
        // The person's bots are suspended and reactivated with them; their
        // credentials stay and fail while the bot is suspended.
        if !suspended {
            slath_db::hidden_content::show(&mut tx, user).await?;
        }
        let bots = if suspended {
            slath_db::sessions::delete_all_for_user(&mut *tx, user, None).await?;
            slath_db::tokens::revoke_all_for_user(&mut *tx, user).await?;
            slath_db::bots::suspend_with_owner(&mut *tx, user).await?
        } else {
            slath_db::bots::reactivate_with_owner(&mut *tx, user).await?
        };
        tx.commit().await.map_err(ServiceError::internal)?;
        let action = if suspended {
            "admin.user.suspend"
        } else {
            "admin.user.unsuspend"
        };
        self.audit(
            subject,
            action,
            Target::new("user", Some(*user.as_uuid())),
            serde_json::json!({"username": name, "bots": bots}),
        )
        .await;
        Ok(())
    }

    /// Hides everything that a suspended account and its bots have written,
    /// closes what they have open, and makes their repositories private; or
    /// shows it again. Reactivating the account shows it, too.
    pub async fn admin_set_hidden(
        &self,
        subject: &Subject,
        sudo: bool,
        name: &str,
        hidden: bool,
    ) -> Result<()> {
        self.require_site_admin(subject)?;
        if !sudo {
            return Err(ServiceError::SudoRequired);
        }
        let user = self.admin_target(name).await?;
        Self::not_self(subject, user)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let account = slath_db::users::get(&mut *tx, user).await?;
        let account = account.ok_or(ServiceError::NotFound)?;
        if account.kind == UserKind::Bot {
            return Err(ServiceError::conflict(
                "What a bot has written is hidden with its owner’s.".to_owned(),
            ));
        }
        if hidden && account.state != UserState::Suspended {
            return Err(ServiceError::conflict(
                "Suspend the account first.".to_owned(),
            ));
        }
        let things = if hidden {
            slath_db::blobs::set_user_avatar(&mut tx, user, None).await?;
            slath_db::hidden_content::hide(&mut tx, user).await?
        } else {
            slath_db::hidden_content::show(&mut tx, user).await?
        };
        tx.commit().await.map_err(ServiceError::internal)?;
        self.avatar_index.invalidate();
        if hidden {
            // Once their texts are gone, so that the notices don't say them.
            for (ns, repo, n) in
                slath_db::hidden_content::open_merge_requests(&self.pool, user).await?
            {
                if let Err(e) = self.set_mr_open(subject, &ns, &repo, n, false).await {
                    tracing::warn!(error = %e, "closing !{n} of a hidden account failed");
                }
            }
            slath_db::hidden_content::hide_closed(&self.pool, user).await?;
        }
        let action = if hidden {
            "admin.user.hide"
        } else {
            "admin.user.show"
        };
        self.audit(
            subject,
            action,
            Target::new("user", Some(*user.as_uuid())),
            serde_json::json!({"username": name, "things": things}),
        )
        .await;
        Ok(())
    }

    /// The accounts whose content is hidden (site administrators).
    pub async fn hidden_accounts(&self, subject: &Subject) -> Result<Vec<UserId>> {
        self.require_site_admin(subject)?;
        Ok(slath_db::hidden_content::accounts(&self.pool).await?)
    }

    /// Whether everybody but administrators should find no page of the
    /// account.
    pub async fn is_hidden_from(&self, subject: &Subject, user: UserId) -> Result<bool> {
        Ok(self.require_site_admin(subject).is_err()
            && slath_db::hidden_content::is_hidden(&self.pool, user).await?)
    }

    /// Grants or revokes site administration.
    pub async fn admin_set_admin(
        &self,
        subject: &Subject,
        sudo: bool,
        name: &str,
        admin: bool,
    ) -> Result<()> {
        self.require_site_admin(subject)?;
        if !sudo {
            return Err(ServiceError::SudoRequired);
        }
        let user = self.admin_target(name).await?;
        Self::not_self(subject, user)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        Self::still_admin(&mut tx, subject).await?;
        slath_db::users::set_admin(&mut *tx, user, admin).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let action = if admin {
            "admin.user.grant_admin"
        } else {
            "admin.user.revoke_admin"
        };
        self.audit(
            subject,
            action,
            Target::new("user", Some(*user.as_uuid())),
            serde_json::json!({"username": name}),
        )
        .await;
        Ok(())
    }

    pub async fn admin_orgs(
        &self,
        subject: &Subject,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<slath_db::orgs::Org>> {
        self.require_site_admin(subject)?;
        Ok(slath_db::orgs::list_all(&self.pool, offset as i64, limit as i64).await?)
    }

    pub async fn admin_repos(
        &self,
        subject: &Subject,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<slath_db::repos::Repo>> {
        self.require_site_admin(subject)?;
        Ok(slath_db::repos::list_all(&self.pool, offset as i64, limit as i64).await?)
    }

    /// Audit events for site administrators (any) or organization owners (their org).
    pub async fn audit_events(
        &self,
        subject: &Subject,
        filter: &slath_db::audit::Filter,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<slath_db::audit::Event>> {
        let runs_server = self.require_site_admin(subject).is_ok();
        if !runs_server {
            let Some(org) = filter.org_id else {
                return Err(ServiceError::NotFound);
            };
            let Subject::User {
                id,
                state: UserState::Active,
                ..
            } = subject
            else {
                return Err(ServiceError::NotFound);
            };
            let role =
                slath_db::orgs::role_of(&self.pool, slath_core::ids::OrgId::from_uuid(org), *id)
                    .await?;
            if role != Some(slath_db::orgs::OrgRole::Owner) {
                return Err(ServiceError::NotFound);
            }
        }
        let mut events =
            slath_db::audit::list(&self.pool, filter, offset as i64, limit as i64).await?;
        if !runs_server {
            // Where members connect from is the business of those who run
            // the server, not of an organization's owners.
            for e in &mut events {
                e.actor_ip = None;
            }
        }
        Ok(events)
    }

    pub async fn health(&self, subject: &Subject) -> Result<Health> {
        self.require_site_admin(subject)?;
        Ok(Health {
            git_version: self
                .runner
                .check_version()
                .await
                .map(|v| v.to_string())
                .map_err(|e| e.to_string()),
            schema: slath_db::schema_version(&self.pool).await?.unwrap_or(0),
            required_schema: slath_db::REQUIRED_SCHEMA,
            jobs: slath_db::jobs::stats(&self.pool).await?,
        })
    }
}

/// The outcome of the last scheduled backup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ScheduledBackup {
    /// When it finished (Unix seconds).
    pub at: i64,
    /// The backup's directory, or why it failed.
    pub result: Result<String, String>,
}

/// Key in `instance_settings`.
const LAST_BACKUP: &str = "scheduled_backup";

impl Services {
    /// Records a scheduled backup's outcome (the server's backup task).
    pub async fn record_scheduled_backup(&self, outcome: &ScheduledBackup) -> Result<()> {
        let v = serde_json::to_value(outcome).map_err(ServiceError::internal)?;
        slath_db::settings::set(&self.pool, LAST_BACKUP, &v).await?;
        Ok(())
    }

    /// The last scheduled backup, without authorization (CLI diagnostics).
    pub async fn last_scheduled_backup_unchecked(&self) -> Result<Option<ScheduledBackup>> {
        Ok(slath_db::settings::get(&self.pool, LAST_BACKUP)
            .await?
            .and_then(|v| serde_json::from_value(v).ok()))
    }

    /// The last scheduled backup, for site administrators.
    pub async fn last_scheduled_backup(
        &self,
        subject: &Subject,
    ) -> Result<Option<ScheduledBackup>> {
        self.require_site_admin(subject)?;
        self.last_scheduled_backup_unchecked().await
    }
}
