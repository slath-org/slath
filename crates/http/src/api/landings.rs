// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/landings`: what landed, which of it still waits for
//! a person's review, and what became of it.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use slath_db::mr_landings::Landing;
use slath_service::outcomes::Tally;
use utoipa::{IntoParams, ToSchema};

use super::request::{Json, Query};
use super::support::{PageParams, page_of};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// A merge request, or a part of its stack, that has landed.
#[derive(Serialize, ToSchema)]
pub struct MrLanding {
    pub merge_request: i32,
    /// Counts up in the merge request, since a stack can land in parts.
    pub number: i32,
    pub revision: i32,
    pub target_branch: String,
    /// What the target pointed to before and after.
    pub before_oid: String,
    pub after_oid: String,
    /// Why it had less than the full review: `tier` (its review tier asks
    /// for fewer approvals than the branch does), `accountable` (only the
    /// accountable person has reviewed it), and `one_maintainer` (the
    /// one-maintainer policy met a requirement). Empty if it had that.
    pub reasons: Vec<String>,
    /// Its review tier, if the branch has any.
    pub tier: Option<String>,
    /// The tier that a check proposed when it landed, if the branch has such
    /// a check. It was only recorded.
    pub proposed_tier: Option<String>,
    /// The review it had: `independent`, `accountable`, or `none`.
    pub review: String,
    pub landed_at: String,
    /// Who merged it; `null` once that account is gone.
    pub landed_by: Option<String>,
    /// Who answered for it then.
    pub accountable: Option<String>,
    /// When a person looked at it since.
    pub reviewed_at: Option<String>,
    /// Who did; `null` also once that account is gone.
    pub reviewed_by: Option<String>,
    /// How many files landed, and how many of them the reviewer had marked
    /// as viewed.
    pub files_total: Option<i32>,
    pub files_viewed: Option<i32>,
    /// What became of it, as Git shows: `reverted` (a later change undoes it
    /// exactly), `changed_again` (one changed its lines soon after), `held`
    /// (neither), `open` (it's too early to say), or `unknown` (something
    /// was too large to compare).
    pub outcome: &'static str,
    /// The commit that reverted or changed it, its merge request, if any,
    /// and when Slath saw it.
    pub outcome_oid: Option<String>,
    pub outcome_merge_request: Option<i32>,
    pub outcome_at: Option<String>,
}

impl From<Landing> for MrLanding {
    fn from(landing: Landing) -> Self {
        let reviewed = landing.reviewed.as_ref();
        Self {
            merge_request: landing.mr,
            number: landing.number,
            revision: landing.revision,
            reviewed_at: reviewed.map(|review| Time::from(review.at).iso),
            files_total: reviewed.map(|review| review.files_total),
            files_viewed: reviewed.map(|review| review.files_viewed),
            outcome: landing.outcome.state(),
            outcome_at: landing.outcome.at.map(|at| Time::from(at).iso),
            outcome_oid: landing.outcome.commit,
            outcome_merge_request: landing.outcome.mr,
            reviewed_by: landing.reviewed.and_then(|review| review.by),
            target_branch: landing.target_branch,
            before_oid: landing.before,
            after_oid: landing.after,
            reasons: landing.reasons,
            tier: landing.tier,
            proposed_tier: landing.proposed_tier,
            review: landing.review,
            landed_at: Time::from(landing.landed_at).iso,
            landed_by: landing.landed_by,
            accountable: landing.accountable,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct MrLandingPage {
    pub items: Vec<MrLanding>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LandingFilter {
    /// `false`: only those that had less than the full review and still wait
    /// for one. `true`: only those that a person has reviewed since.
    pub reviewed: Option<bool>,
}

/// What landed in a repository on branches with review tiers, or with less than the full review, the oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/landings", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), LandingFilter, PageParams),
    responses((status = 200, body = MrLandingPage), (status = 404, body = super::Problem)))]
pub async fn list_landings(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(filter): Query<LandingFilter>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let services = &state.services;
    let found = services.repo_landings(&s, (&ns, &repo), filter.reviewed, (offset, limit));
    let (landings, more) = found.await?;
    let landings: Vec<MrLanding> = landings.into_iter().map(Into::into).collect();
    Ok(page_of(&state, &uri, landings, offset, limit, more))
}

/// How the landings under one review tier turned out.
#[derive(Serialize, ToSchema)]
pub struct TierOutcomes {
    /// `null`: the branch had no tiers.
    pub tier: Option<String>,
    pub landings: i64,
    /// Neither reverted nor changed again soon.
    pub held: i64,
    pub changed_again: i64,
    pub reverted: i64,
    /// Something was too large to compare.
    pub unknown: i64,
    /// It's too early to say.
    pub open: i64,
}

impl From<Tally> for TierOutcomes {
    fn from(t: Tally) -> Self {
        Self {
            held: t.held(),
            tier: t.tier,
            landings: t.landings,
            changed_again: t.changed_again,
            reverted: t.reverted,
            unknown: t.unknown,
            open: t.open,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct LandingOutcomes {
    /// By the tier that applied.
    pub tiers: Vec<TierOutcomes>,
    /// By the tier that a check proposed, where one did. How much of that
    /// held says how well the check judges, not that its tier was applied.
    pub proposed: Vec<TierOutcomes>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OutcomeFilter {
    /// Only what landed on this branch.
    pub branch: Option<String>,
    /// What landed in so many days, 90 by default and 3650 at most.
    #[param(minimum = 1, maximum = 3650)]
    pub days: Option<i32>,
}

/// How often what landed was reverted or changed again soon, per review tier.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/landings/outcomes", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), OutcomeFilter),
    responses((status = 200, body = LandingOutcomes), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn landing_outcomes(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    Query(filter): Query<OutcomeFilter>,
) -> Result<Json<LandingOutcomes>, AppError> {
    let services = &state.services;
    let found = services.landing_outcomes(&s, (&ns, &repo), filter.branch.as_deref(), filter.days);
    let found = found.await?;
    Ok(Json(LandingOutcomes {
        tiers: found.tiers.into_iter().map(Into::into).collect(),
        proposed: found.proposed.into_iter().map(Into::into).collect(),
    }))
}

/// Records that you have looked at what landed. It's for people who can approve merge requests, but not for its author or whoever was accountable for it.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/landings/{landing}/review", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("landing" = i32, Path)),
    responses((status = 200, body = MrLanding), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn review_landing(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, landing)): Path<(String, String, i32, i32)>,
) -> Result<Json<MrLanding>, AppError> {
    let services = &state.services;
    let reviewed = services.review_landing(&s, (&ns, &repo, number), landing);
    Ok(Json(reviewed.await?.into()))
}

/// Opens a merge request that undoes what landed, on a branch that Slath makes (`revert-7`). It needs the same reviews and checks as any other. `409` with `merge_conflicts` if later changes touch the same lines.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/landings/{landing}/revert", tag = "merge requests", security(("token" = ["repo:write", "mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("landing" = i32, Path)),
    responses((status = 201, body = super::merge_requests::MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn revert_landing(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, landing)): Path<(String, String, i32, i32)>,
) -> Result<(StatusCode, Json<super::merge_requests::MergeRequest>), AppError> {
    let services = &state.services;
    let made = services.revert_landing(&s, (&ns, &repo, number), landing);
    let made = super::merge_requests::render(&state, &s, &ns, &repo, made.await?);
    Ok((StatusCode::CREATED, Json(made.await?)))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/landings",
            Access::Resource,
            axum::routing::get(list_landings),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/landings/outcomes",
            Access::Resource,
            axum::routing::get(landing_outcomes),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/landings/{landing}/review",
            Access::Resource,
            axum::routing::post(review_landing),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/landings/{landing}/revert",
            Access::Resource,
            axum::routing::post(revert_landing),
        )
}
