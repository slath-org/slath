// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deleting a person's account. The person does it themselves (the
//! settings page, in sudo mode) and site administrators do it from the
//! command line. It's refused while the person owns a repository or is an
//! organization's only owner; otherwise the account is anonymized in one
//! transaction, then the person's bots are stopped and the work orders
//! they delegated end. What depends on their access (accountability) is
//! computed and needs nothing more.

use slath_core::authz::{Credential, Subject, UserKind, UserState};
use slath_core::ids::UserId;

use crate::Services;
use crate::audit::Target;
use crate::error::{Result, ServiceError};

/// What deleting an account blocks on, and what it will do.
#[derive(Debug, Clone, Default)]
pub struct DeletionPlan {
    /// Repositories the person owns (`ns/name`): transfer or delete them.
    pub repos: Vec<String>,
    /// Organizations with no other owner.
    pub orgs: Vec<String>,
    /// They're the only active site administrator. This stops the person,
    /// not the command line, where another one can be made.
    pub last_admin: bool,
    /// The person's bots that aren't stopped yet.
    pub bots: Vec<String>,
    /// Open work orders that end: `(ns/repo, number)`.
    pub orders: Vec<(String, i32)>,
    /// Open merge requests that will need someone to take
    /// responsibility: `(ns/repo, number, title)`.
    pub merge_requests: Vec<(String, i32, String)>,
}

impl DeletionPlan {
    /// Whether something keeps the person from deleting the account.
    #[must_use]
    pub fn blocked(&self) -> bool {
        !self.repos.is_empty() || !self.orgs.is_empty() || self.last_admin
    }
}

const LAST_ADMIN: &str = "make someone else an administrator first";

fn refused(what: &[String]) -> ServiceError {
    ServiceError::conflict(format!(
        "The account can't be deleted yet: {}.",
        what.join("; ")
    ))
}

impl Services {
    /// The person `name` if `subject` may delete their account: they
    /// themselves in a browser session, or the system (the command line).
    async fn deletable(&self, subject: &Subject, name: &str) -> Result<slath_db::users::User> {
        let u = slath_db::users::get_by_name(&self.pool, name.trim())
            .await?
            .filter(|u| u.kind == UserKind::Human && u.state != UserState::Deleted);
        match subject {
            Subject::System => u.ok_or_else(|| {
                ServiceError::invalid("name", "unknown", "There's no person with this name.")
            }),
            Subject::User {
                id,
                credential: Credential::Session,
                ..
            } => u.filter(|u| u.id == *id).ok_or(ServiceError::NotFound),
            Subject::User { .. } => Err(ServiceError::Forbidden),
            _ => Err(ServiceError::Unauthenticated),
        }
    }

    /// What deleting `name`'s account blocks on and will do.
    pub async fn deletion_plan(&self, subject: &Subject, name: &str) -> Result<DeletionPlan> {
        let u = self.deletable(subject, name).await?;
        self.plan_for(u.id).await
    }

    async fn plan_for(&self, user: UserId) -> Result<DeletionPlan> {
        let repo_name = |r: &slath_db::repos::Repo| format!("{}/{}", r.namespace, r.name);
        let bots = slath_db::bots::list_for_owner(&self.pool, slath_db::bots::BotOwner::User(user))
            .await?;
        let mut orders = Vec::new();
        let mut order_ids = Vec::new();
        // Every bot not stopped yet, a suspended one included, so none can
        // come back without its owner.
        let by_bots = bots
            .iter()
            .filter(|b| b.stopped_at.is_none() && b.state != UserState::Deleted);
        let mut all = slath_db::work_orders::open_by_creator(&self.pool, user).await?;
        for b in by_bots.clone() {
            all.extend(slath_db::work_orders::open_for_bot(&self.pool, b.id, None).await?);
        }
        for o in all {
            if order_ids.contains(&o.id) {
                continue;
            }
            order_ids.push(o.id);
            if let Some(r) = slath_db::repos::get(&self.pool, o.repo_id).await? {
                orders.push((repo_name(&r), o.number));
            }
        }
        let mut merge_requests = Vec::new();
        for id in slath_db::account_deletion::accountable_candidates(&self.pool, user).await? {
            let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
                continue;
            };
            if self.accountable(&m).await?.id() != Some(user) {
                continue;
            }
            if let Some(r) = slath_db::repos::get(&self.pool, m.repo_id).await? {
                merge_requests.push((repo_name(&r), m.number, m.title));
            }
        }
        Ok(DeletionPlan {
            repos: slath_db::account_deletion::owned_repos(&self.pool, user).await?,
            orgs: slath_db::account_deletion::sole_owned_orgs(&self.pool, user).await?,
            last_admin: slath_db::account_deletion::active_admins(&self.pool).await? == [user],
            bots: by_bots.map(|b| b.name.clone()).collect(),
            orders,
            merge_requests,
        })
    }

    /// Deletes `name`'s account and returns what it did; 409 while
    /// something blocks it. Audited as `user.delete`.
    pub async fn delete_account(&self, subject: &Subject, name: &str) -> Result<DeletionPlan> {
        let u = self.deletable(subject, name).await?;
        let plan = self.plan_for(u.id).await?;
        let themselves = !matches!(subject, Subject::System);
        let mut what = Vec::new();
        if !plan.repos.is_empty() {
            what.push(format!(
                "transfer or delete {} first",
                plan.repos.join(", ")
            ));
        }
        if !plan.orgs.is_empty() {
            what.push(format!("give {} another owner first", plan.orgs.join(", ")));
        }
        if plan.last_admin && themselves {
            what.push(LAST_ADMIN.to_owned());
        }
        if !what.is_empty() {
            return Err(refused(&what));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // Again, now that no other administrator can leave meanwhile.
        if themselves && slath_db::account_deletion::lock_active_admins(&mut *tx).await? == [u.id] {
            return Err(refused(&[LAST_ADMIN.to_owned()]));
        }
        slath_db::blobs::set_user_avatar(&mut tx, u.id, None).await?;
        slath_db::blocks::forget(&mut *tx, u.id).await?;
        slath_db::hidden_content::forget(&mut *tx, u.id).await?;
        if !slath_db::account_deletion::anonymize(&mut tx, u.id).await? {
            return Err(ServiceError::NotFound);
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        self.avatar_index.invalidate();
        // What hangs off the person ends now, not at the next sweep.
        let mut stopped = 0;
        for b in &plan.bots {
            if let Ok(bot) = self.system_bot(b).await {
                stopped += usize::from(
                    self.stop_with_reason(subject, &bot, "owner_deleted")
                        .await?,
                );
            }
        }
        for o in slath_db::work_orders::open_by_creator(&self.pool, u.id).await? {
            self.order_goes_on(&o).await?;
        }
        self.audit(
            subject,
            "user.delete",
            Target::new("user", Some(*u.id.as_uuid())),
            serde_json::json!({"user": u.name, "bots_stopped": stopped,
                               "work_orders": plan.orders.len(),
                               "merge_requests_without_accountable": plan.merge_requests.len()}),
        )
        .await;
        Ok(plan)
    }
}
