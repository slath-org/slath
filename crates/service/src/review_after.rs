// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review after landing: what a lower review tier, the accountable person's
//! review, or the one-maintainer policy let land stays on a list until
//! somebody else has looked at it. It never holds anything up.

use slath_core::authz::{Action, Subject};
use slath_core::ids::MergeRequestId;
use slath_db::merge_requests::MergeRequest;
use slath_db::mr_landings::{self as db, Landing};
use slath_git::ObjectId;

use crate::Services;
use crate::accountable::person;
use crate::audit::Target;
use crate::error::{Result, ServiceError};
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;

impl Services {
    /// What of `m` has landed, if its branch has review tiers or it had less
    /// than the full review.
    pub async fn landings(&self, m: &MergeRequest) -> Result<Vec<Landing>> {
        let of = db::Filter {
            repo: m.repo_id,
            mrs: Some(&[m.id]),
            is_reviewed: None,
            window: self.outcome_window(),
        };
        Ok(db::list(&self.pool, of, (0, i64::MAX)).await?)
    }

    /// What of these merge requests of a repository nobody has reviewed yet.
    pub async fn open_landings(
        &self,
        a: &RepoAccess,
        mrs: &[MergeRequestId],
    ) -> Result<Vec<Landing>> {
        let of = db::Filter {
            repo: a.repo.id,
            mrs: Some(mrs),
            is_reviewed: Some(false),
            window: self.outcome_window(),
        };
        Ok(db::list(&self.pool, of, (0, i64::MAX)).await?)
    }

    /// How many merge requests of a repository have such landings.
    pub async fn open_landings_count(&self, a: &RepoAccess) -> Result<i64> {
        Ok(db::count_open(&self.pool, a.repo.id).await?)
    }

    /// A page of a repository's, those that landed first first, and whether
    /// there are more.
    pub async fn repo_landings(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        is_reviewed: Option<bool>,
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<Landing>, bool)> {
        let a = self.mrs_access(subject, ns, repo, Action::RepoRead).await?;
        let of = db::Filter {
            repo: a.repo.id,
            mrs: None,
            is_reviewed,
            window: self.outcome_window(),
        };
        let number = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let page = (number(offset), number(limit.saturating_add(1)));
        let mut found = db::list(&self.pool, of, page).await?;
        let has_more = found.len() > limit;
        found.truncate(limit);
        Ok((found, has_more))
    }

    /// Whether `subject` can review a landing: like approving, it's for
    /// people with write access, and not for those whose approval wouldn't
    /// have counted. What had the full review needs none.
    #[must_use]
    pub fn can_review_landing(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        landing: &Landing,
    ) -> bool {
        person(subject).is_ok_and(|me| {
            !landing.reasons.is_empty()
                && a.can(subject, Action::MrApprove)
                && landing.accountable_id != Some(me)
                && m.author_id != Some(me)
        })
    }

    /// Records that `subject` has looked at what landed, and at how much of
    /// it. It's no approval, and changes nothing about the merge.
    pub async fn review_landing(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        landing: i32,
    ) -> Result<Landing> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let me = person(subject)?;
        let found = |all: Vec<Landing>| {
            let mut all = all.into_iter().filter(|l| !l.reasons.is_empty());
            all.find(|l| l.number == landing)
                .ok_or(ServiceError::NotFound)
        };
        let of = found(self.landings(&m).await?)?;
        if !self.can_review_landing(subject, (&a, &m), &of) {
            return Err(ServiceError::Forbidden);
        }
        let parse = |oid: &str| ObjectId::parse(oid).map_err(ServiceError::internal);
        let (before, after) = (parse(&of.before)?, parse(&of.after)?);
        let seen = self.coverage_of(&m, me, Some(&before), &after).await?;
        let viewed = i32::try_from(seen.seen.len()).unwrap_or(i32::MAX);
        let coverage = (viewed.min(seen.files_total), seen.files_total);
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        if !db::mark_reviewed(&mut *tx, (m.id, landing), me, coverage).await? {
            return Err(ServiceError::conflict(
                "Someone has reviewed it already.".to_owned(),
            ));
        }
        let what = serde_json::json!({
            "landing": landing, "files_viewed": coverage.0, "files_total": coverage.1,
        });
        slath_db::issues::insert_event(
            &mut *tx,
            m.repo_id,
            "merge_request",
            *m.id.as_uuid(),
            Some(me),
            "reviewed_after_landing",
            &what,
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let target = Target::new("merge_request", Some(*m.id.as_uuid()));
        let target = target.in_repo(*a.repo.id.as_uuid());
        self.audit(subject, "mr.review_landing", target, what).await;
        found(self.landings(&m).await?)
    }

    /// Reminds of at most `limit` landings that nobody has reviewed, each
    /// once: whoever was asked for a review and hasn't given one, and the
    /// accountable person, who can ask somebody. Where only one person has
    /// write access, nobody else could review it, so nobody hears of it.
    pub(crate) async fn remind_of_landings(&self, limit: i64) -> Result<usize> {
        let mut sent = 0;
        for due in db::take_due(&self.pool, limit).await? {
            match self.remind_of_landing(&due).await {
                Ok(true) => sent += 1,
                Ok(false) => {}
                Err(e) => tracing::warn!(error = %e, mr = %due.mr, "a review reminder failed"),
            }
        }
        Ok(sent)
    }

    async fn remind_of_landing(&self, due: &db::Due) -> Result<bool> {
        let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, due.mr).await? else {
            return Ok(false);
        };
        let a = self
            .repo_access_by_id(&Subject::System, m.repo_id, Action::RepoRead)
            .await?;
        if self.sole_maintainer(&a.repo).await?.is_some() {
            return Ok(false);
        }
        let mut users = slath_db::notifications::requested_reviewers(&self.pool, m.id).await?;
        users.extend(due.accountable.filter(|who| !users.contains(who)));
        let sent = !users.is_empty();
        if sent {
            self.notify_mr(None, &m, MrActivity::NotReviewedSince(users))
                .await;
        }
        Ok(sent)
    }
}
