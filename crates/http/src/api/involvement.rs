// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI involvement in a merge request: what Slath saw (bots' commits, work
//! orders, context records) apart from what is claimed (commit trailers).

use axum::Router;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::request::{Json, Query};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A commit of the range that a bot brought into the repository.
#[derive(Serialize, ToSchema)]
pub struct ObservedCommitBody {
    pub commit: String,
    pub bot: String,
    /// The number of the work order whose task token pushed it.
    pub order: Option<i32>,
    /// Slath wrote it for the bot (applied suggestions, branch updates).
    pub written_by_slath: bool,
}

/// What Slath saw (evidence class observed).
#[derive(Serialize, ToSchema)]
pub struct ObservedBody {
    /// Only commits with something observed, oldest first.
    pub commits: Vec<ObservedCommitBody>,
    /// Context records bound to it that the caller can see.
    pub context_records: usize,
}

/// A commit trailer that says an agent took part (evidence class claimed).
#[derive(Serialize, ToSchema)]
pub struct TrailerBody {
    pub commit: String,
    pub key: String,
    pub value: String,
    /// The agent of a `Co-authored-by` address, by the maintained list.
    pub agent: Option<String>,
    /// The value when it's one absolute http(s) URL. Slath never fetches it.
    pub url: Option<String>,
}

/// A merge request's disclosure of AI involvement: its author's claim.
/// Each level is `none`, `assisted`, or `generated`.
#[derive(Serialize, ToSchema)]
pub struct DisclosureBody {
    pub untrusted_content: bool,
    /// The standing of who gave it, then.
    pub origin: super::TextOrigin,
    pub author: Option<String>,
    pub code: String,
    pub tests: String,
    pub docs: String,
    pub review: String,
    /// The tools, as free text.
    pub tools: Option<String>,
    pub updated_at: String,
}

impl From<slath_service::involvement::Disclosure> for DisclosureBody {
    fn from(d: slath_service::involvement::Disclosure) -> Self {
        Self {
            untrusted_content: true,
            origin: super::TextOrigin::parse(&d.origin),
            author: d.author,
            code: d.code,
            tests: d.tests,
            docs: d.docs,
            review: d.review,
            tools: d.tools,
            updated_at: crate::ui::Time::from(d.at).iso,
        }
    }
}

/// What is claimed (evidence class claimed).
#[derive(Serialize, ToSchema)]
pub struct ClaimedBody {
    /// `null` until someone gives it.
    pub disclosure: Option<DisclosureBody>,
    pub trailers: Vec<TrailerBody>,
}

/// AI involvement in a merge request's current revision or one change
/// version.
#[derive(Serialize, ToSchema)]
pub struct InvolvementBody {
    pub observed: ObservedBody,
    pub claimed: ClaimedBody,
    /// Whether the repository requires a disclosure of this merge request
    /// before it merges.
    pub disclosure_required: bool,
    /// What couldn't be read exactly, in words.
    pub incomplete: Vec<String>,
}

impl From<slath_service::involvement::Involvement> for InvolvementBody {
    fn from(i: slath_service::involvement::Involvement) -> Self {
        Self {
            observed: ObservedBody {
                commits: i
                    .observed
                    .commits
                    .into_iter()
                    .map(|c| ObservedCommitBody {
                        commit: c.commit,
                        bot: c.bot,
                        order: c.order,
                        written_by_slath: c.written_by_slath,
                    })
                    .collect(),
                context_records: i.observed.context_records,
            },
            claimed: ClaimedBody {
                disclosure: i.claimed.disclosure.map(Into::into),
                trailers: i
                    .claimed
                    .trailers
                    .into_iter()
                    .map(|t| TrailerBody {
                        commit: t.commit,
                        key: t.key.to_owned(),
                        value: t.value,
                        agent: t.agent.map(str::to_owned),
                        url: t.url,
                    })
                    .collect(),
            },
            disclosure_required: i.disclosure_required,
            incomplete: i.incomplete,
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InvolvementQuery {
    /// A change version's commit in the current revision: only its own
    /// commit.
    pub commit: Option<String>,
}

/// AI involvement in a merge request's current revision, or in one of its
/// change versions: observed (bots' commits, work orders, commits Slath
/// wrote for a bot, context records) apart from claimed (commit trailers).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/involvement", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), InvolvementQuery),
    responses((status = 200, body = InvolvementBody), (status = 404, body = super::Problem)))]
pub async fn get_involvement(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<InvolvementQuery>,
) -> Result<Json<InvolvementBody>, AppError> {
    let i = state
        .services
        .mr_involvement(&s, (&ns, &repo, number), q.commit.as_deref())
        .await?;
    Ok(Json(i.into()))
}

/// A disclosure as given: each area `none`, `assisted`, or `generated`.
/// The service checks the fields (after who may give it), so a missing
/// one is a 422 for that field.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscloseRequest {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub tests: String,
    #[serde(default)]
    pub docs: String,
    #[serde(default)]
    pub review: String,
    /// The tools, at most 200 characters.
    pub tools: Option<String>,
}

/// Gives or replaces a merge request's disclosure of AI involvement, for
/// those who may edit its description (a bot's task token on its order's
/// merge request too). "none" everywhere is a disclosure too. It's a
/// claim: it never satisfies a requirement other than a required
/// disclosure.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/disclosure", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = DiscloseRequest,
    responses((status = 200, body = DisclosureBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn disclose_ai(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<serde_json::Value>,
) -> Result<Json<DisclosureBody>, AppError> {
    super::support::may_write_merge_requests(&state, &s, &ns, &repo).await?;
    let b: DiscloseRequest = super::support::strict_body(b)?;
    let input = slath_service::involvement::DisclosureInput {
        code: b.code,
        tests: b.tests,
        docs: b.docs,
        review: b.review,
        tools: b.tools,
    };
    let d = state
        .services
        .disclose_ai(&s, (&ns, &repo, number), &input)
        .await?;
    Ok(Json(d.into()))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/involvement",
            Access::Resource,
            axum::routing::get(get_involvement),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/disclosure",
            Access::Resource,
            axum::routing::post(disclose_ai),
        )
}
