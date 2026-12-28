// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/ci/settings`: what a repository's admins decide
//! about CI.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use slath_db::ci_settings::Change;
use utoipa::ToSchema;

use super::request::Json;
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
    /// How what bots with write access push runs: `never` without an
    /// approval; `isolated` without secrets and only on ephemeral runners
    /// that accept external jobs, but by itself, unless a job reads a
    /// secret; or `always` like what people push, with the secrets.
    pub trust_bot_runs: String,
    /// Whose external runs start without approval: `none`, or
    /// `previous_contributors` for people of whom a merge request has been
    /// merged before. They still get no secrets.
    pub auto_approve_external_for: String,
}

impl From<slath_db::ci_settings::Settings> for CiSettings {
    fn from(settings: slath_db::ci_settings::Settings) -> Self {
        Self {
            read_github_workflows: settings.read_github_workflows,
            trust_bot_runs: settings.trust_bot_runs,
            auto_approve_external_for: settings.auto_approve_external_for,
        }
    }
}

/// What's left out stays as it is.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCiSettings {
    pub read_github_workflows: Option<bool>,
    pub trust_bot_runs: Option<String>,
    pub auto_approve_external_for: Option<String>,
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
    Ok(Json(settings.into()))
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
    let change = Change {
        read_github_workflows: update.read_github_workflows,
        trust_bot_runs: update.trust_bot_runs.as_deref(),
        auto_approve_external_for: update.auto_approve_external_for.as_deref(),
    };
    services.set_ci_settings(&s, (&ns, &repo), change).await?;
    let settings = services.ci_settings(&s, &ns, &repo).await?;
    Ok(Json(settings.into()))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/ci/settings",
        Access::Resource,
        get(get_ci_settings).patch(update_ci_settings),
    )
}
