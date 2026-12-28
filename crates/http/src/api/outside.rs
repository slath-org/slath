// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge requests from people who have no role in a repository: accepting
//! them, and whose next ones don't have to wait for that.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use slath_core::authz::Subject;
use slath_service::outside::{Trusted, TrustedIn};
use utoipa::ToSchema;

use super::ApiUser;
use super::merge_requests::{MergeRequest, render};
use super::orgs::org_id;
use super::request::{OptionalJson, Query};
use super::support::{PageParams, page};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// Somebody without a role whose merge requests don't wait in triage.
#[derive(Serialize, ToSchema)]
pub struct TrustedContributor {
    pub username: String,
    /// Null if that account is gone.
    pub trusted_by: Option<String>,
    pub created_at: String,
}

impl From<Trusted> for TrustedContributor {
    fn from(t: Trusted) -> Self {
        Self {
            username: t.name,
            trusted_by: t.by,
            created_at: Time::from(t.since).iso,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct TrustedContributorPage {
    pub items: Vec<TrustedContributor>,
    pub next_cursor: Option<String>,
}

#[derive(Default, Deserialize, ToSchema)]
pub struct AcceptMergeRequest {
    /// Its author's next ones don't wait either.
    #[serde(default)]
    pub trust: bool,
}

/// Accepts a merge request from outside (members, not bots): its reviewers
/// are asked, watchers hear of it, and CI starts as it does for any code from
/// outside, so its runs can still wait for approval. Repeating it changes
/// nothing.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/accept", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body(content = Option<AcceptMergeRequest>),
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn accept_mr(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    OptionalJson(body): OptionalJson<AcceptMergeRequest>,
) -> Result<Response, AppError> {
    let trust = body.unwrap_or_default().trust;
    let services = &state.services;
    services
        .accept_mr(&subject, &ns, &repo, number, trust)
        .await?;
    let (_, m) = services.mr(&subject, &ns, &repo, number).await?;
    let m = render(&state, &subject, &ns, &repo, m).await?;
    Ok(axum::Json(m).into_response())
}

async fn list(
    state: &AppState,
    subject: &Subject,
    place: TrustedIn<'_>,
    uri: &Uri,
    p: &PageParams,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(state)?, p.limit(state.config.limits.api_page_max));
    let services = &state.services;
    let trusted = services.trusted_contributors(subject, place, (offset, limit + 1));
    let items: Vec<TrustedContributor> = trusted.await?.into_iter().map(Into::into).collect();
    Ok(page(state, uri, items, offset, limit))
}

/// The people without a role in the repository whose merge requests don't
/// wait in triage (members), by name. Those trusted in the whole
/// organization are on its own list.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/trusted-contributors", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), PageParams),
    responses((status = 200, body = TrustedContributorPage), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let place = TrustedIn::Repo {
        namespace: &ns,
        name: &repo,
    };
    list(&state, &subject, place, &uri, &p).await
}

/// Lets a person's merge requests skip triage in the repository, and the
/// limit of open ones (members, not bots). It gives them no role, and CI
/// treats their code as before.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/trusted-contributors/{name}", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    change(&state, &subject, (&ns, &repo), &name, true).await
}

/// Lets a person's next merge requests wait in triage again.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/trusted-contributors/{name}", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn delete_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    change(&state, &subject, (&ns, &repo), &name, false).await
}

async fn change(
    state: &AppState,
    subject: &Subject,
    (namespace, repo): (&str, &str),
    person: &str,
    is_trusted: bool,
) -> Result<StatusCode, AppError> {
    let place = TrustedIn::Repo {
        namespace,
        name: repo,
    };
    state
        .services
        .set_trusted_contributor(subject, place, person, is_trusted)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The people whose merge requests don't wait in triage in any of an
/// organization's repositories (owners), by name.
#[utoipa::path(get, path = "/api/v1/orgs/{org}/trusted-contributors", tag = "orgs", security(("token" = ["user:read"])), params(("org" = String, Path), PageParams),
    responses((status = 200, body = TrustedContributorPage), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_org_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path(org): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let place = TrustedIn::Org(org_id(&state, &org).await?);
    list(&state, &subject, place, &uri, &p).await
}

/// Lets a person's merge requests skip triage in all of an organization's
/// repositories (owners, not bots).
#[utoipa::path(put, path = "/api/v1/orgs/{org}/trusted-contributors/{name}", tag = "orgs", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_org_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((org, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let place = TrustedIn::Org(org_id(&state, &org).await?);
    let services = &state.services;
    services
        .set_trusted_contributor(&subject, place, &name, true)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Lets a person's next merge requests wait in triage again, unless a
/// repository trusts them itself.
#[utoipa::path(delete, path = "/api/v1/orgs/{org}/trusted-contributors/{name}", tag = "orgs", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn delete_org_trusted(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((org, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let place = TrustedIn::Org(org_id(&state, &org).await?);
    let services = &state.services;
    services
        .set_trusted_contributor(&subject, place, &name, false)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post, put};
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/accept",
            Access::Resource,
            post(accept_mr),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/trusted-contributors",
            Access::Resource,
            get(list_trusted),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/trusted-contributors/{name}",
            Access::Resource,
            put(put_trusted).delete(delete_trusted),
        )
        .route_as(
            "/api/v1/orgs/{org}/trusted-contributors",
            Access::Resource,
            get(list_org_trusted),
        )
        .route_as(
            "/api/v1/orgs/{org}/trusted-contributors/{name}",
            Access::Resource,
            put(put_org_trusted).delete(delete_org_trusted),
        )
}
