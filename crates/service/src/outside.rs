// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge requests from people who have no role in a repository.
//!
//! A repository can have a member look at them first (triage), limit how many
//! one person can have open, or take none. Whom its members trust skips all
//! of it. Being trusted is no role: it doesn't let CI run somebody's code.

use serde_json::json;
use slath_core::authz::{Action, Scope, Subject, UserKind};
use slath_core::ids::{OrgId, UserId};
use slath_core::origin::Origin;
use slath_db::merge_requests::MergeRequest;
use slath_db::outside::{self as db, Within};
pub use slath_db::outside::{Facts, Rules, Takes, Trusted};

use slath_workflow::trigger::Activity;

use crate::Services;
use crate::accountable::person;
use crate::audit::Target;
use crate::error::{ConflictCode, Result, ServiceError};
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;
use crate::tokens::user_with_scope;

/// Why a member closes a merge request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Policy,
    NotPlanned,
    Duplicate,
    Spam,
}

impl CloseReason {
    pub const ALL: [Self; 4] = [Self::Policy, Self::NotPlanned, Self::Duplicate, Self::Spam];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::NotPlanned => "not_planned",
            Self::Duplicate => "duplicate",
            Self::Spam => "spam",
        }
    }

    /// As a sentence says it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Policy => "doesn't follow the contribution rules",
            Self::NotPlanned => "not planned",
            Self::Duplicate => "duplicate",
            Self::Spam => "spam",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        let known = Self::ALL.into_iter().find(|r| r.as_str() == value);
        known.ok_or_else(|| {
            let why = "Choose policy, not_planned, duplicate, or spam.";
            ServiceError::invalid("close_reason", "invalid", why)
        })
    }
}

/// How a merge request may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Admission {
    pub attention: &'static str,
    /// The person from outside, and how many they can have open.
    cap: Option<(UserId, i16)>,
}

/// Where somebody is trusted: a repository, or all of an organization's.
#[derive(Debug, Clone, Copy)]
pub enum TrustedIn<'a> {
    Repo { namespace: &'a str, name: &'a str },
    Org(OrgId),
}

const fn is_bot(subject: &Subject) -> bool {
    matches!(
        subject,
        Subject::User {
            kind: UserKind::Bot,
            ..
        }
    )
}

impl Services {
    /// The person behind an account that has no role here, and whose person
    /// has none either: themselves, or whose bot it is.
    async fn outsider(&self, subject: &Subject, a: &RepoAccess) -> Result<Option<UserId>> {
        let Subject::User { id, .. } = subject else {
            return Ok(None);
        };
        if a.ctx.role.is_some() {
            return Ok(None);
        }
        let person = self.person_behind(*id).await?;
        let facts = slath_db::repos::role_facts(&self.pool, a.repo.id, person).await?;
        let is_member =
            facts.org_role.is_some() || self.granted_role(&a.repo, person).await?.is_some();
        Ok((!is_member).then_some(person))
    }

    async fn person_behind(&self, account: UserId) -> Result<UserId> {
        let owner = slath_db::users::bot_owner_user(&self.pool, account).await?;
        Ok(owner.unwrap_or(account))
    }

    /// How a merge request of the subject starts, or why the repository
    /// takes none from them.
    pub(crate) async fn admit_mr(&self, subject: &Subject, a: &RepoAccess) -> Result<Admission> {
        // A bot's work reaches its reviewers once it's ready.
        let mut admission = Admission {
            attention: if is_bot(subject) {
                "iterating"
            } else {
                "ready"
            },
            cap: None,
        };
        let rules = Rules::of(&a.repo);
        if rules == Rules::default() {
            return Ok(admission);
        }
        let Some(person) = self.outsider(subject, a).await? else {
            return Ok(admission);
        };
        if db::is_trusted(&self.pool, a.repo.id, person).await? {
            return Ok(admission);
        }
        match rules.takes {
            Takes::Open => {}
            Takes::Triage => admission.attention = "triage",
            Takes::Members => {
                return Err(ServiceError::coded(
                    ConflictCode::MembersOnly,
                    "This repository takes merge requests from its members only.",
                ));
            }
        }
        admission.cap = rules.open_max.map(|most| (person, most));
        Ok(admission)
    }

    /// Why the repository takes no merge request from the subject now, for
    /// the page before they write one.
    pub async fn mr_refusal(&self, subject: &Subject, a: &RepoAccess) -> Result<Option<String>> {
        let refused = match self.admit_mr(subject, a).await {
            Ok(admission) => {
                let mut db = self.pool.acquire().await.map_err(ServiceError::internal)?;
                self.check_open_max(&mut db, a, admission).await
            }
            Err(e) => Err(e),
        };
        match refused {
            Ok(()) => Ok(None),
            Err(ServiceError::Conflict(why)) => Ok(Some(why.detail)),
            Err(e) => Err(e),
        }
    }

    /// Refuses one more than a person from outside can have open. The
    /// caller holds the repository's row, so two at once can't both pass.
    pub(crate) async fn check_open_max(
        &self,
        tx: &mut sqlx::PgConnection,
        a: &RepoAccess,
        admission: Admission,
    ) -> Result<()> {
        let Some((person, most)) = admission.cap else {
            return Ok(());
        };
        if db::open_of(tx, a.repo.id, person).await? < i64::from(most) {
            return Ok(());
        }
        let many = if most == 1 {
            "one merge request".to_owned()
        } else {
            format!("{most} merge requests")
        };
        Err(ServiceError::coded(
            ConflictCode::TooManyOpen,
            format!(
                "This repository lets people from outside have {many} open at a time. Close one, or wait until one is merged."
            ),
        ))
    }

    /// A member takes a merge request from outside: from now on it's like
    /// any other, and everybody who was held back hears of it. It doesn't
    /// let CI run its code. With `trust`, the author's next ones don't
    /// wait. Only people decide that.
    pub async fn accept_mr(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        number: i32,
        trust: bool,
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        self.authorize(subject, &a, Action::MrTriage)?;
        let by = person(subject)?;
        if m.state != "open" {
            return Err(crate::conflicts::not_open(&m));
        }
        let waits = m.attention == "triage";
        if waits && self.disclosure_requirement(&m).await?.is_some() {
            return Err(ServiceError::coded(
                ConflictCode::DisclosureMissing,
                "Its author has to disclose AI involvement first: this repository asks for it.",
            ));
        }
        let author = match m.author_id {
            Some(author) if trust => Some(self.person_behind(author).await?),
            _ => None,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let next = if m.origin == Origin::Bot {
            "iterating"
        } else {
            "ready"
        };
        let accepted =
            slath_db::merge_requests::set_attention(&mut *tx, m.id, &["triage"], next).await?;
        let trusted = match author {
            Some(author) => db::trust(&mut *tx, Within::Repo(a.repo.id), author, by).await?,
            None => false,
        };
        if accepted {
            slath_db::issues::insert_event(
                &mut *tx,
                a.repo.id,
                "merge_request",
                *m.id.as_uuid(),
                Some(by),
                "accepted",
                &json!({ "trusted": trusted }),
            )
            .await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if let (true, Some(author)) = (trusted, author) {
            let target = Target::repo(*a.repo.id.as_uuid());
            self.audit_trust(subject, target, author, true).await;
        }
        if accepted {
            let m = self.mr(subject, ns, repo, number).await?.1;
            self.record_mr_references(&a, &m).await;
            self.notify_mr(Some(by), &m, MrActivity::Accepted).await;
            self.trigger_mr_workflows(Some(by), m.id, Activity::Opened)
                .await;
        }
        Ok(())
    }

    /// Sets whose merge requests from outside the repository takes, and how
    /// many of one person at once (administrators).
    pub async fn set_outside_rules(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        takes: &str,
        open_max: Option<i64>,
    ) -> Result<()> {
        self.authorize(subject, a, Action::RepoSettings)?;
        let takes = Takes::parse(takes).ok_or_else(|| {
            let why = "Choose open, triage, or members.";
            ServiceError::invalid("outside_merge_requests", "invalid", why)
        })?;
        let open_max = match open_max {
            None => None,
            Some(most) => match i16::try_from(most) {
                Ok(most @ 1..=100) => Some(most),
                _ => {
                    return Err(ServiceError::invalid(
                        "outside_open_max",
                        "range",
                        "Enter a number from 1 to 100, or nothing for no limit.",
                    ));
                }
            },
        };
        let rules = Rules { takes, open_max };
        if Rules::of(&a.repo) == rules {
            return Ok(());
        }
        db::set_rules(&self.pool, a.repo.id, rules).await?;
        let details = json!({ "merge_requests": takes.as_str(), "open_max": open_max });
        let target = Target::repo(*a.repo.id.as_uuid());
        self.audit(subject, "repo.outside", target, details).await;
        Ok(())
    }

    /// How many merge requests wait for a member's look, for members.
    pub async fn mrs_in_triage(&self, subject: &Subject, a: &RepoAccess) -> Result<i64> {
        if !a.can(subject, Action::MrTriage) {
            return Ok(0);
        }
        Ok(db::waiting(&self.pool, a.repo.id).await?)
    }

    /// What became of the authors' other merge requests here.
    pub async fn outside_facts(&self, mrs: &[MergeRequest]) -> Result<Vec<Facts>> {
        let ids: Vec<_> = mrs.iter().map(|m| m.id).collect();
        Ok(db::facts(&self.pool, &ids).await?)
    }

    /// Where the subject may see and change whom the members trust. An
    /// organization's list needs the token scope, a repository's what
    /// triage needs.
    async fn trust_manager(
        &self,
        subject: &Subject,
        place: TrustedIn<'_>,
        scope: Scope,
    ) -> Result<(Within, Target)> {
        match place {
            TrustedIn::Repo { namespace, name } => {
                let a = self
                    .mrs_access(subject, namespace, name, Action::MrTriage)
                    .await?;
                let target = Target::repo(*a.repo.id.as_uuid());
                Ok((Within::Repo(a.repo.id), target))
            }
            TrustedIn::Org(org) => {
                user_with_scope(subject, scope)?;
                let view = self.org_view(subject, org).await?;
                if !view.can_manage {
                    return Err(ServiceError::NotFound);
                }
                let target = Target::new("organization", Some(*org.as_uuid()));
                Ok((Within::Namespace(view.org.namespace_id), target))
            }
        }
    }

    /// Whom the members trust there, by name.
    pub async fn trusted_contributors(
        &self,
        subject: &Subject,
        place: TrustedIn<'_>,
        (offset, limit): (usize, usize),
    ) -> Result<Vec<Trusted>> {
        let (within, _) = self.trust_manager(subject, place, Scope::UserRead).await?;
        let page = (offset as i64, limit as i64);
        Ok(db::trusted(&self.pool, within, page).await?)
    }

    /// Trusts a person's merge requests there, or doesn't anymore. Those
    /// that wait already still wait.
    pub async fn set_trusted_contributor(
        &self,
        subject: &Subject,
        place: TrustedIn<'_>,
        name: &str,
        is_trusted: bool,
    ) -> Result<()> {
        let (within, target) = self.trust_manager(subject, place, Scope::UserWrite).await?;
        // An agent can sort, but it's people who trust people.
        let by = person(subject)?;
        let user = self.account_named(name).await?;
        if self.person_behind(user).await? != user {
            let why = "This is a bot. Choose the person whose bot it is.";
            return Err(ServiceError::invalid("username", "bot", why));
        }
        let changed = if is_trusted {
            db::trust(&self.pool, within, user, by).await?
        } else {
            db::untrust(&self.pool, within, user).await?
        };
        if changed {
            self.audit_trust(subject, target, user, is_trusted).await;
        }
        Ok(())
    }

    async fn audit_trust(&self, subject: &Subject, target: Target, user: UserId, trusted: bool) {
        let action = if trusted {
            "contributor.trust"
        } else {
            "contributor.untrust"
        };
        let details = json!({ "user_id": user.to_string() });
        self.audit(subject, action, target, details).await;
    }
}
