// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The accountable person of a merge request: the one person who answers
//! for it. By default that's its author, the person who delegated its work
//! order, or its bot's owning user; an organization's bot has nobody until
//! a person with write access takes responsibility. The accountable person
//! can hand it to another writer, who has to accept. Like the author's,
//! their approval never counts for it, so a bot's work always needs
//! someone else's review.

use slath_core::authz::{Action, Subject, UserKind, UserState};
use slath_core::ids::UserId;
use slath_db::merge_requests::MergeRequest;

use crate::Services;
use crate::audit::Target;
use crate::conflicts;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// Who is accountable, and how they came to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: UserId,
    pub name: String,
    /// `author`, `work_order`, `bot_owner`, `taken`, or `accepted`.
    pub how: &'static str,
    /// The work order's number, for `work_order`.
    pub order: Option<i32>,
}

/// A merge request's accountable person and a pending handover.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Accountable {
    /// `None`: nobody is, so it can't be marked ready or land.
    pub person: Option<Person>,
    /// The person a handover waits for, by ID and name.
    pub offered_to: Option<(UserId, String)>,
}

impl Accountable {
    /// The accountable person's ID, if any.
    #[must_use]
    pub fn id(&self) -> Option<UserId> {
        self.person.as_ref().map(|p| p.id)
    }

    /// `{name, how, order, offered_to}`, or `null` with nobody.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        match &self.person {
            Some(p) => serde_json::json!({
                "name": p.name,
                "how": p.how,
                "work_order": p.order,
                "offered_to": self.offered_to.as_ref().map(|(_, n)| n),
            }),
            None => serde_json::Value::Null,
        }
    }
}

/// The subject's ID when it's an active person; bots and others can't be
/// accountable.
fn person(subject: &Subject) -> Result<UserId> {
    match subject {
        Subject::User {
            id,
            kind: UserKind::Human,
            state: UserState::Active,
            ..
        } => Ok(*id),
        Subject::User { .. } => Err(ServiceError::Forbidden),
        _ => Err(ServiceError::Unauthenticated),
    }
}

impl Services {
    /// A person, not deleted, by ID with their name.
    async fn living_person(&self, id: UserId) -> Result<Option<String>> {
        Ok(slath_db::users::get(&self.pool, id)
            .await?
            .filter(|u| u.kind == UserKind::Human && u.state != UserState::Deleted)
            .map(|u| u.name))
    }

    /// A person's name while they may still do `action` in `repo`, so
    /// someone who left or lost the access it takes answers for nothing.
    async fn able_person(
        &self,
        id: UserId,
        repo: slath_core::ids::RepoId,
        action: Action,
    ) -> Result<Option<String>> {
        let Some(u) = slath_db::users::get(&self.pool, id).await? else {
            return Ok(None);
        };
        if u.kind != UserKind::Human || u.state == UserState::Deleted {
            return Ok(None);
        }
        let s = crate::notifications::user_subject(id, &u);
        let able = match self.repo_access_by_id(&s, repo, action).await {
            Ok(a) => a.can(&s, action),
            Err(ServiceError::NotFound | ServiceError::Forbidden) => false,
            Err(e) => return Err(e),
        };
        Ok(able.then_some(u.name))
    }

    /// The accountable person of `m`, computed on every read: an author
    /// while they can push to its source repository, everyone else while
    /// they have write access to it.
    pub async fn accountable(&self, m: &MergeRequest) -> Result<Accountable> {
        let offered_to = match m.accountable_offer_id {
            Some(u) => self.living_person(u).await?.map(|n| (u, n)),
            None => None,
        };
        let writer = |id| self.able_person(id, m.repo_id, Action::MrApprove);
        let person = |id, name, how, order| {
            Some(Person {
                id,
                name,
                how,
                order,
            })
        };
        // Taken or accepted: stored, and replaces the default.
        if let Some(u) = m.accountable_id {
            let how = if m.accountable_how.as_deref() == Some("accepted") {
                "accepted"
            } else {
                "taken"
            };
            return Ok(Accountable {
                person: match writer(u).await? {
                    Some(n) => person(u, n, how, None),
                    None => None,
                },
                offered_to,
            });
        }
        let Some(author) = m.author_id else {
            return Ok(Accountable::default());
        };
        let Some(a) = slath_db::users::get(&self.pool, author).await? else {
            return Ok(Accountable::default());
        };
        if a.state == UserState::Deleted {
            return Ok(Accountable::default());
        }
        let found = if a.kind == UserKind::Human {
            match m.source_repo_id {
                Some(src) => match self.able_person(author, src, Action::RepoPush).await? {
                    Some(n) => person(author, n, "author", None),
                    None => None,
                },
                None => None,
            }
        } else if let Some(o) = self.order_of_mr(m).await?.filter(|o| o.bot_id == author) {
            match o.creator_id {
                Some(c) => match writer(c).await? {
                    Some(n) => person(c, n, "work_order", Some(o.number)),
                    None => None,
                },
                None => None,
            }
        } else {
            match slath_db::users::bot_owner_user(&self.pool, author).await? {
                Some(c) => match writer(c).await? {
                    Some(n) => person(c, n, "bot_owner", None),
                    None => None,
                },
                None => None,
            }
        };
        Ok(Accountable {
            person: found,
            offered_to,
        })
    }

    /// Whether `user` may be accountable for merge requests of `a`'s
    /// repository: an active person with write access.
    async fn may_be_accountable(&self, a: &RepoAccess, user: UserId) -> Result<bool> {
        let Some(u) = slath_db::users::get(&self.pool, user).await? else {
            return Ok(false);
        };
        if u.kind != UserKind::Human || u.state != UserState::Active {
            return Ok(false);
        }
        let s = crate::notifications::user_subject(user, &u);
        Ok(self
            .repo_access_by_id(&s, a.repo.id, Action::MrApprove)
            .await
            .is_ok_and(|x| x.can(&s, Action::MrApprove)))
    }

    /// Takes responsibility for a merge request nobody is accountable for.
    pub async fn take_responsibility(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        number: i32,
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        if !a.can(subject, Action::MrApprove) {
            return Err(ServiceError::Forbidden);
        }
        let me = person(subject)?;
        if m.state != "open" {
            return Err(conflicts::not_open_as(
                &m,
                "Only an open merge request needs someone to take responsibility.",
            ));
        }
        if let Some(p) = self.accountable(&m).await?.person {
            return Err(ServiceError::conflict(format!(
                "{} is accountable for it already; they can hand it over to you.",
                p.name
            )));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if !slath_db::merge_requests::set_accountable(&mut *tx, m.id, me, "taken", false).await? {
            return Err(self.closed_now(&m).await);
        }
        self.accountable_event(&mut tx, &m, me, "accountable_taken", None)
            .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit_accountable(subject, &a, &m, "mr.accountable_take", None)
            .await;
        Ok(())
    }

    /// Offers the merge request to `to`, a person with write access, who
    /// has to accept. Only the accountable person may.
    pub async fn hand_over(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        number: i32,
        to: &str,
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let me = person(subject)?;
        if self.accountable(&m).await?.id() != Some(me) || !a.can(subject, Action::MrApprove) {
            return Err(ServiceError::Forbidden);
        }
        let not = || {
            ServiceError::invalid(
                "to",
                "invalid",
                format!(
                    "{} isn't a person with write access to this repository.",
                    to.trim()
                ),
            )
        };
        let target = slath_db::users::get_by_name(&self.pool, to.trim())
            .await?
            .ok_or_else(not)?;
        if target.id == me {
            return Err(ServiceError::invalid(
                "to",
                "invalid",
                "You're accountable for it already.",
            ));
        }
        if !self.may_be_accountable(&a, target.id).await? {
            return Err(not());
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if !slath_db::merge_requests::set_accountable_offer(&mut *tx, m.id, Some(target.id), None)
            .await?
        {
            return Err(self.closed_now(&m).await);
        }
        self.accountable_event(&mut tx, &m, me, "accountable_offered", Some(&target.name))
            .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit_accountable(
            subject,
            &a,
            &m,
            "mr.accountable_handover",
            Some(&target.name),
        )
        .await;
        self.notify_mr(
            Some(me),
            &m,
            crate::notifications::MrActivity::Handover(target.id),
        )
        .await;
        Ok(())
    }

    /// Ends a pending handover: `accept` (the offered person becomes
    /// accountable), `decline` (by the offered person), or `withdraw` (by
    /// the accountable person).
    pub async fn answer_handover(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        number: i32,
        answer: &str,
    ) -> Result<()> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let me = person(subject)?;
        let acc = self.accountable(&m).await?;
        let Some((to, to_name)) = acc.offered_to.clone() else {
            return Err(ServiceError::conflict(
                "No handover of this merge request is waiting.".into(),
            ));
        };
        let allowed = match answer {
            "accept" | "decline" => to == me,
            "withdraw" => acc.id() == Some(me),
            _ => return Err(ServiceError::NotFound),
        };
        if !allowed {
            return Err(ServiceError::Forbidden);
        }
        if answer == "accept" && !self.may_be_accountable(&a, me).await? {
            return Err(ServiceError::Forbidden);
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let done = if answer == "accept" {
            slath_db::merge_requests::set_accountable(&mut *tx, m.id, me, "accepted", true).await?
        } else {
            slath_db::merge_requests::set_accountable_offer(&mut *tx, m.id, None, Some(to)).await?
        };
        if !done {
            return Err(ServiceError::conflict(
                "That handover is no longer waiting.".into(),
            ));
        }
        let (kind, action) = match answer {
            "accept" => ("accountable_accepted", "mr.accountable_accept"),
            "decline" => ("accountable_declined", "mr.accountable_decline"),
            _ => ("accountable_withdrawn", "mr.accountable_withdraw"),
        };
        let from = acc.person.as_ref().map(|p| p.name.as_str());
        let other = if answer == "withdraw" {
            Some(to_name.as_str())
        } else {
            from
        };
        self.accountable_event(&mut tx, &m, me, kind, other).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit_accountable(subject, &a, &m, action, other).await;
        Ok(())
    }

    async fn accountable_event(
        &self,
        tx: &mut sqlx::PgConnection,
        m: &MergeRequest,
        actor: UserId,
        kind: &str,
        other: Option<&str>,
    ) -> Result<()> {
        slath_db::issues::insert_event(
            &mut *tx,
            m.repo_id,
            "merge_request",
            *m.id.as_uuid(),
            Some(actor),
            kind,
            &serde_json::json!({"user": other}),
        )
        .await?;
        Ok(())
    }

    async fn audit_accountable(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        action: &str,
        other: Option<&str>,
    ) {
        self.audit(
            subject,
            action,
            Target::new("merge_request", Some(*m.id.as_uuid())).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": m.number, "user": other}),
        )
        .await;
    }

    /// What the viewer may do about accountability on `m`: take it, hand
    /// it over, accept or decline an offer, or withdraw one.
    pub async fn accountable_actions(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        acc: &Accountable,
    ) -> Result<AccountableActions> {
        let Ok(me) = person(subject) else {
            return Ok(AccountableActions::default());
        };
        if m.state != "open" || !a.can(subject, Action::MrApprove) {
            return Ok(AccountableActions::default());
        }
        let offered_to_me = acc.offered_to.as_ref().is_some_and(|(u, _)| *u == me);
        let mine = acc.id() == Some(me);
        Ok(AccountableActions {
            take: acc.person.is_none(),
            hand_over: mine,
            withdraw: mine && acc.offered_to.is_some(),
            answer: offered_to_me,
        })
    }
}

/// The merge box's row: unmet while nobody is accountable, and met with
/// the name when it isn't the author (a person's own merge request reads
/// as before, without a row).
#[must_use]
pub fn requirement(a: &Accountable) -> Option<crate::mr_reviews::Requirement> {
    let Some(p) = &a.person else {
        return Some(crate::mr_reviews::unmet(
            "accountable",
            "No one is accountable for it.",
            "Take responsibility",
        ));
    };
    let mut reason = match (p.how, p.order) {
        ("author", _) if a.offered_to.is_none() => return None,
        ("author", _) => format!("{} is accountable for it, as its author.", p.name),
        ("work_order", n) => format!(
            "{} is accountable for it, having delegated work order {}.",
            p.name,
            n.unwrap_or_default()
        ),
        ("bot_owner", _) => format!("{} is accountable for it, as the bot's owner.", p.name),
        ("taken", _) => format!("{} took responsibility for it.", p.name),
        (_, _) => format!("{} accepted responsibility for it.", p.name),
    };
    if let Some((_, to)) = &a.offered_to {
        reason.push_str(&format!(" Offered to {to}, who hasn't accepted yet."));
    }
    Some(crate::mr_reviews::met("accountable", reason))
}

/// What the viewer may do about a merge request's accountability.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AccountableActions {
    pub take: bool,
    pub hand_over: bool,
    pub withdraw: bool,
    /// Accept or decline the handover offered to them.
    pub answer: bool,
}

/// Only the accountable person records a review of a bot's work.
pub(crate) const ONLY_ACCOUNTABLE: &str =
    "Only the person accountable for it can record that review, for changes a bot made.";

impl Services {
    /// Which of `units` a bot made: a change version whose commit a bot's
    /// push brought in or Slath wrote for a bot; a revision reviewed as a
    /// whole when every commit of its range is such a commit (past
    /// `limits.review_max_commits`, it isn't).
    pub(crate) async fn bot_made(
        &self,
        m: &MergeRequest,
        units: &[crate::tiers::Unit],
    ) -> Result<std::collections::HashMap<Option<uuid::Uuid>, bool>> {
        let dir = self.repo_path(m.repo_id);
        let mut out = std::collections::HashMap::new();
        for u in units {
            let oids: Vec<String> = if u.id.is_some() {
                vec![u.head.as_str().to_owned()]
            } else {
                let max = self.config.limits.review_max_commits;
                let commits = slath_git::browse::messages_range(
                    &self.runner,
                    &dir,
                    u.base.as_ref(),
                    &u.head,
                    max + 1,
                )
                .await
                .map_err(ServiceError::internal)?;
                if commits.is_empty() || commits.len() > max {
                    out.insert(u.id, false);
                    continue;
                }
                commits.iter().map(|(o, _)| o.as_str().to_owned()).collect()
            };
            let arrivals = slath_db::bot_commits::arrivals(&self.pool, m.repo_id, &oids).await?;
            out.insert(
                u.id,
                oids.iter().all(|o| arrivals.iter().any(|a| &a.oid == o)),
            );
        }
        Ok(out)
    }

    /// Whether `me` may record an accountable review of `m`'s bot work.
    pub async fn offers_accountable_review(&self, m: &MergeRequest, me: UserId) -> Result<bool> {
        if m.state != "open" {
            return Ok(false);
        }
        match self.check_accountable_review(m, me, None).await {
            Ok(()) => Ok(true),
            Err(ServiceError::Invalid(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Refuses an accountable review unless the subject is the merge
    /// request's accountable person and its current revision has a version
    /// a bot made, for the whole merge request.
    pub(crate) async fn check_accountable_review(
        &self,
        m: &MergeRequest,
        me: UserId,
        change: Option<&str>,
    ) -> Result<()> {
        if change.is_some_and(|c| !c.trim().is_empty()) {
            return Err(ServiceError::invalid(
                "change",
                "accountable_review",
                "The accountable person's review covers the whole merge request.",
            ));
        }
        let refuse = || ServiceError::invalid("verdict", "accountable_review", ONLY_ACCOUNTABLE);
        if self.accountable(m).await?.id() != Some(me) {
            return Err(refuse());
        }
        let units = self.landing_units(m, m, None).await?;
        if !self.bot_made(m, &units).await?.values().any(|b| *b) {
            return Err(refuse());
        }
        Ok(())
    }

    /// The `accountable_review` requirement for the changes `needs` says
    /// need it (bot-made ones; the tiers make person-made ones need an
    /// approval instead), and whether the accountable person's review met
    /// it; `None` when no change needs it.
    pub(crate) async fn accountable_review_requirement(
        &self,
        m: &MergeRequest,
        lands: &MergeRequest,
        upto: Option<usize>,
        needs: &(dyn Fn(Option<uuid::Uuid>) -> bool + Sync),
        policy: Option<&crate::one_maintainer::PolicyReview>,
    ) -> Result<Option<(crate::mr_reviews::Requirement, bool)>> {
        use crate::mr_reviews::{met, unmet};
        let units: Vec<_> = self
            .landing_units(m, lands, upto)
            .await?
            .into_iter()
            .filter(|u| needs(u.id))
            .collect();
        if units.is_empty() {
            return Ok(None);
        }
        if let Some(p) = policy.filter(|p| p.review.is_some()) {
            return Ok(Some((
                met(
                    "accountable_review",
                    format!(
                        "Reviewed by {} under the one-maintainer policy, for the bot's changes.",
                        p.name
                    ),
                ),
                false,
            )));
        }
        let acc = self.accountable(m).await?;
        let Some(who) = acc.id() else {
            return Ok(Some((
                unmet(
                    "accountable_review",
                    "Needs the accountable person's review of the bot's changes; nobody is accountable for it.",
                    "Take responsibility",
                ),
                false,
            )));
        };
        let name = acc.json()["name"].as_str().unwrap_or_default().to_owned();
        let reviews = slath_db::mr_reviews::list(&self.pool, m.id).await?;
        let latest = reviews
            .iter()
            .rev()
            .find(|r| r.reviewer_id == Some(who) && r.verdict == "accountable_review");
        let mut h = self.history(m, m.revisions).await?;
        h.dismiss_stale = true;
        let missing: Vec<String> = units
            .iter()
            .filter(|u| {
                !latest.is_some_and(|r| match u.id {
                    Some(k) => h.change_carried(r.revision_seq, k),
                    None => h.carried_pub(r.revision_seq),
                })
            })
            .map(|u| u.label.clone().unwrap_or_default())
            .collect();
        Ok(Some(if missing.is_empty() {
            (
                met(
                    "accountable_review",
                    format!("{name} reviewed the bot's changes as the accountable person."),
                ),
                true,
            )
        } else {
            let on = missing
                .iter()
                .filter(|l| !l.is_empty())
                .cloned()
                .collect::<Vec<_>>();
            // Changes are named only in a stack.
            let tail = if on.is_empty() || units.len() == 1 {
                String::new()
            } else {
                format!(": {}", on.join(", "))
            };
            (
                unmet(
                    "accountable_review",
                    format!(
                        "Needs {name}'s review as the accountable person for the bot's changes{tail}."
                    ),
                    "Review it as the accountable person",
                ),
                false,
            )
        }))
    }
}
