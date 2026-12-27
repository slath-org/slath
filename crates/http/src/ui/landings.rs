// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review after landing on the pages of merge requests: what landed with
//! less than the full review, and the button of those who can review it.

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use slath_core::authz::{Action, Subject};
use slath_db::merge_requests::MergeRequest;
use slath_db::mr_landings::Landing;
use slath_service::error::{FieldError, ServiceError};
use slath_service::repos::RepoAccess;

use super::PageCtx;
use super::merge_requests::{mr_page, mr_url, number};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;

/// What follows "landed", without a full stop.
pub(super) fn how(landing: &Landing) -> String {
    let tier = landing.tier.as_ref();
    let tier = tier
        .map(|name| format!(" (tier {name})"))
        .unwrap_or_default();
    match (landing.review.as_str(), &landing.accountable) {
        _ if landing.reasons.iter().any(|why| why == "one_maintainer") => {
            "under the one-maintainer policy".to_owned()
        }
        ("independent", _) => format!("with fewer approvals than usual{tier}"),
        ("accountable", Some(name)) => {
            format!("after a review only by {name}, who is accountable for it{tier}")
        }
        _ => format!("without another person's review{tier}"),
    }
}

/// The words and the address of what has changed its lines since they landed.
fn changed_by(landing: &Landing, (ns, repo): (&str, &str)) -> Option<(String, String)> {
    let became = &landing.outcome;
    if became.what.as_deref() != Some("changed_again") {
        return None;
    }
    if let Some(mr) = became.mr {
        return Some((format!("!{mr}"), mr_url(ns, repo, mr, "")));
    }
    let commit = became.commit.as_ref()?;
    let url = format!("/{ns}/{repo}/commit/{commit}");
    Some(("a later commit".to_owned(), url))
}

/// A landing that the viewer can review, on the page of its merge request.
pub(super) struct ToReview {
    pub number: i32,
    pub how: String,
    pub changed_by: Option<(String, String)>,
    pub can_revert: bool,
    pub can_open_issue: bool,
}

impl ToReview {
    pub(super) async fn load(
        state: &AppState,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
    ) -> Result<Vec<Self>, AppError> {
        let open = state.services.open_landings(a, &[m.id]).await?;
        let mine = |of: &&Landing| state.services.can_review_landing(subject, (a, m), of);
        let mine: Vec<&Landing> = open.iter().filter(mine).collect();
        let shown = mine.iter().map(|landing| Self {
            number: landing.number,
            how: match mine.len() {
                1 => format!("Landed {}", how(landing)),
                _ => format!("Part {} landed {}", landing.number, how(landing)),
            },
            changed_by: changed_by(landing, (&a.repo.namespace, &a.repo.name)),
            can_revert: a.can(subject, Action::RepoPush) && a.can(subject, Action::MrCreate),
            can_open_issue: a.repo.issues_enabled && a.can(subject, Action::IssueCreate),
        });
        Ok(shown.collect())
    }
}

fn landing_of(landing: &str) -> Result<i32, AppError> {
    landing.parse().map_err(|_| AppError::not_found())
}

/// `POST …/merge-requests/{n}/landings/{landing}/review`: the viewer has
/// looked at what landed.
pub(super) async fn review(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, landing)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let (n, landing) = (number(&n)?, landing_of(&landing)?);
    let reviewed = state
        .services
        .review_landing(&s.subject, (&ns, &repo, n), landing);
    match reviewed.await {
        // Or somebody else was faster.
        Ok(_) | Err(ServiceError::Conflict(_)) => {
            let back = mr_url(&ns, &repo, n, "?status=reviewed_after");
            Ok(Redirect::to(&back).into_response())
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/merge-requests/{n}/landings/{landing}/revert`: opens a merge
/// request that undoes it.
pub(super) async fn revert(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, landing)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let (n, landing) = (number(&n)?, landing_of(&landing)?);
    let made = state
        .services
        .revert_landing(&s.subject, (&ns, &repo, n), landing);
    let errors = match made.await {
        Ok(made) => return Ok(Redirect::to(&mr_url(&ns, &repo, made.number, "")).into_response()),
        Err(ServiceError::Invalid(errors)) => errors,
        Err(ServiceError::Conflict(why)) => {
            let field = format!("landing-{landing}");
            vec![FieldError::new(&field, "conflict", why.detail)]
        }
        Err(e) => return Err(e.into()),
    };
    mr_page(&state, ctx, &s.subject, (&ns, &repo, n), None, errors).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landing(review: &str, reasons: &[&str], tier: Option<&str>) -> Landing {
        Landing {
            mr: 7,
            number: 1,
            revision: 1,
            target_branch: "main".to_owned(),
            before: "a".repeat(40),
            after: "b".repeat(40),
            tier: tier.map(str::to_owned),
            proposed_tier: None,
            review: review.to_owned(),
            reasons: reasons.iter().map(|&why| why.to_owned()).collect(),
            landed_by: Some("alice".to_owned()),
            landed_at: time::OffsetDateTime::UNIX_EPOCH,
            accountable_id: None,
            accountable: Some("alice".to_owned()),
            reviewed: None,
            outcome: slath_db::mr_landings::Became::default(),
        }
    }

    #[test]
    fn it_says_what_was_missing() {
        let text = |review, reasons: &[&str], tier| how(&landing(review, reasons, tier));
        assert_eq!(
            text("none", &["tier"], Some("docs")),
            "without another person's review (tier docs)"
        );
        assert_eq!(
            text("independent", &["tier"], Some("small")),
            "with fewer approvals than usual (tier small)"
        );
        assert_eq!(
            text("accountable", &["tier", "accountable"], Some("bots")),
            "after a review only by alice, who is accountable for it (tier bots)"
        );
        assert_eq!(
            text("accountable", &["one_maintainer"], None),
            "under the one-maintainer policy"
        );
    }
}
