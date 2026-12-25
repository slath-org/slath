// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners as their admins see them. What runners themselves call is in
//! [`crate::runner_api`].

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::Serialize;
use slath_core::authz::Subject;
use slath_service::runners::RunnerScope;
use utoipa::ToSchema;

use super::ApiUser;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// For `slath-runner register`. It works once.
#[derive(Serialize, ToSchema)]
pub struct RunnerRegistration {
    /// Shown only now.
    pub token: String,
    pub expires_at: String,
}

async fn create(
    state: &AppState,
    s: &Subject,
    scope: RunnerScope<'_>,
) -> Result<Response, AppError> {
    let new = state.services.create_runner_registration(s, scope).await?;
    let body = RunnerRegistration {
        token: new.token.expose().clone(),
        expires_at: crate::ui::Time::from(new.expires_at).iso,
    };
    // That also keeps it out of the answers stored for `Idempotency-Key`.
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    Ok((StatusCode::CREATED, no_store, Json(body)).into_response())
}

/// Makes a token with which one runner can register for this repository
/// (admins). It works for an hour, and only as long as you're an admin.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/ci/runners/registration-token", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn register_repo_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    create(&state, &s, RunnerScope::Repo(&ns, &repo)).await
}

/// Makes a token with which one runner can register for all repositories of
/// an organization (owners).
#[utoipa::path(post, path = "/api/v1/orgs/{org}/ci/runners/registration-token", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path)),
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn register_org_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(org): Path<String>,
) -> Result<Response, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    create(&state, &s, RunnerScope::Org(org)).await
}

/// Makes a token with which one runner can register for every repository of
/// the instance (site administrators).
#[utoipa::path(post, path = "/api/v1/admin/ci/runners/registration-token", tag = "ci", security(("token" = ["admin"])),
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn register_instance_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
) -> Result<Response, AppError> {
    create(&state, &s, RunnerScope::Instance).await
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/runners/registration-token",
            Access::Resource,
            post(register_repo_runner),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/runners/registration-token",
            Access::Resource,
            post(register_org_runner),
        )
        .route_as(
            "/api/v1/admin/ci/runners/registration-token",
            Access::Resource,
            post(register_instance_runner),
        )
}
