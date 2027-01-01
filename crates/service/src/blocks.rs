// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Blocking accounts.
//!
//! In the repositories of whoever blocked it, an account can only read; the
//! policy decides that, so it holds on every surface. Between two people,
//! nothing that the blocked one does reaches the other one, in any
//! repository: the notifications look at [`Services::people_who_blocked`].

use serde_json::json;
use slath_core::authz::{Scope, Subject, UserKind};
use slath_core::ids::{NamespaceId, OrgId, RepoId, UserId};
use slath_db::blocks::{self as db, Block};
use slath_db::orgs::OrgRole;

use crate::Services;
use crate::audit::Target;
use crate::error::{Result, ServiceError};
use crate::orgs::clean_text;
use crate::tokens::user_with_scope;

const NOTE_MAX_CHARS: usize = 500;

/// Whose repositories a block is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockedFrom {
    /// One's own.
    Mine,
    Org(OrgId),
}

/// Who changes the blocks of which namespace.
struct Manager {
    user: UserId,
    namespace: NamespaceId,
}

impl Services {
    async fn block_manager(
        &self,
        subject: &Subject,
        from: BlockedFrom,
        scope: Scope,
    ) -> Result<Manager> {
        let user = user_with_scope(subject, scope)?;
        let namespace = match from {
            BlockedFrom::Mine => {
                let account = slath_db::users::get(&self.pool, user).await?;
                let account = account.ok_or(ServiceError::Unauthenticated)?;
                if account.kind != UserKind::Human {
                    return Err(ServiceError::Forbidden);
                }
                account.namespace_id
            }
            BlockedFrom::Org(org) => {
                let view = self.org_view(subject, org).await?;
                // Only its owners know whom an organization has blocked.
                if !view.can_manage {
                    return Err(ServiceError::NotFound);
                }
                view.org.namespace_id
            }
        };
        Ok(Manager { user, namespace })
    }

    pub async fn blocks(
        &self,
        subject: &Subject,
        from: BlockedFrom,
        (offset, limit): (usize, usize),
    ) -> Result<Vec<Block>> {
        let manager = self.block_manager(subject, from, Scope::UserRead).await?;
        let page = (offset as i64, limit as i64);
        Ok(db::list(&self.pool, manager.namespace, page).await?)
    }

    /// Blocks an account, or changes the note about it.
    pub async fn block(
        &self,
        subject: &Subject,
        from: BlockedFrom,
        name: &str,
        note: &str,
    ) -> Result<()> {
        let manager = self.block_manager(subject, from, Scope::UserWrite).await?;
        let target = self.account_named(name).await?;
        let refuse = |code, why: &str| Err(ServiceError::invalid("username", code, why));
        if target == manager.user {
            return refuse("self", "You can’t block yourself.");
        }
        if let BlockedFrom::Org(org) = from
            && slath_db::orgs::role_of(&self.pool, org, target).await? == Some(OrgRole::Owner)
        {
            return refuse("owner", "An owner of the organization can’t be blocked.");
        }
        let note = clean_text(note, NOTE_MAX_CHARS, "note")?.unwrap_or_default();
        let is_new = db::put(&self.pool, manager.namespace, target, manager.user, &note).await?;
        if is_new {
            self.audit_block(subject, from, "block.add", target, name)
                .await;
        }
        Ok(())
    }

    pub async fn unblock(&self, subject: &Subject, from: BlockedFrom, name: &str) -> Result<()> {
        let manager = self.block_manager(subject, from, Scope::UserWrite).await?;
        let target = self.account_named(name).await?;
        if db::delete(&self.pool, manager.namespace, target).await? {
            self.audit_block(subject, from, "block.remove", target, name)
                .await;
        }
        Ok(())
    }

    /// Whether the subject has blocked an account for themselves.
    pub async fn has_blocked(&self, subject: &Subject, user: UserId) -> Result<bool> {
        let manager = self.block_manager(subject, BlockedFrom::Mine, Scope::UserRead);
        let namespace = manager.await?.namespace;
        Ok(db::contains(&self.pool, namespace, user).await?)
    }

    /// Whether the owner of a repository has blocked an account.
    pub(crate) async fn is_blocked_at(&self, repo: RepoId, user: Option<UserId>) -> Result<bool> {
        match user {
            Some(user) => Ok(db::is_blocked_at(&self.pool, repo, user).await?),
            None => Ok(false),
        }
    }

    /// The people who want to hear nothing from an account.
    pub(crate) async fn people_who_blocked(
        &self,
        user: Option<UserId>,
    ) -> std::result::Result<Vec<UserId>, slath_db::DbError> {
        match user {
            Some(user) => db::people_who_blocked(&self.pool, user).await,
            None => Ok(Vec::new()),
        }
    }

    /// Refuses to ask people for something who have blocked whoever asks.
    pub(crate) async fn check_may_ask(
        &self,
        subject: &Subject,
        field: &str,
        asked: &[UserId],
    ) -> Result<()> {
        let Subject::User { id: asker, .. } = subject else {
            return Ok(());
        };
        if asked.is_empty() {
            return Ok(());
        }
        let blocked_by = db::people_who_blocked(&self.pool, *asker).await?;
        let Some(who) = asked.iter().find(|user| blocked_by.contains(user)) else {
            return Ok(());
        };
        let name = slath_db::users::get(&self.pool, *who).await?;
        let name = name.map(|account| account.name).unwrap_or_default();
        let why = format!("{name} has blocked you.");
        Err(ServiceError::invalid(field, "blocked", why))
    }

    pub(crate) async fn account_named(&self, name: &str) -> Result<UserId> {
        let name = name.trim().trim_start_matches('@');
        let found = slath_db::users::get_by_name(&self.pool, name).await?;
        found.map(|account| account.id).ok_or_else(|| {
            ServiceError::invalid("username", "unknown", "There’s no account with this name.")
        })
    }

    async fn audit_block(
        &self,
        subject: &Subject,
        from: BlockedFrom,
        action: &str,
        user: UserId,
        name: &str,
    ) {
        let mut target = Target::new("user", Some(*user.as_uuid()));
        if let BlockedFrom::Org(org) = from {
            target.org_id = Some(*org.as_uuid());
        }
        self.audit(subject, action, target, json!({ "username": name }))
            .await;
    }
}
