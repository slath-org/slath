// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/ci/settings`: what a repository's admins decide
//! about CI.

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Serialize, ToSchema)]
pub struct CiSettings {
    /// Whether workflows are also read from `.github/workflows`. Off by
    /// default, so that a repository that comes from GitHub doesn't
    /// suddenly run them.
    pub read_github_workflows: bool,
}

/// What's left out stays as it is.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCiSettings {
    pub read_github_workflows: Option<bool>,
}

/// A repository's CI settings.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/ci/settings", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = CiSettings), (status = 404, body = super::Problem)))]
pub async fn get_ci_settings(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<CiSettings>, AppError> {
    let settings = state.services.ci_settings(&s, &ns, &repo).await?;
    Ok(Json(CiSettings {
        read_github_workflows: settings.read_github_workflows,
    }))
}

/// Changes a repository's CI settings (admins).
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/ci/settings", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = UpdateCiSettings,
    responses((status = 200, body = CiSettings), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_ci_settings(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(update): Json<serde_json::Value>,
) -> Result<Json<CiSettings>, AppError> {
    let action = slath_core::authz::Action::RepoSettings;
    let update: UpdateCiSettings =
        super::support::body_for(&state, &s, (&ns, &repo), action, update).await?;
    let services = &state.services;
    if let Some(reads) = update.read_github_workflows {
        services
            .set_read_github_workflows(&s, (&ns, &repo), reads)
            .await?;
    }
    let settings = services.ci_settings(&s, &ns, &repo).await?;
    Ok(Json(CiSettings {
        read_github_workflows: settings.read_github_workflows,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/ci/settings",
        Access::Resource,
        get(get_ci_settings).patch(update_ci_settings),
    )
}
