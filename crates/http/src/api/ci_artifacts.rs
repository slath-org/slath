// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `…/runs/{number}/artifacts/{name}`: what the jobs of a CI run have kept.
//! The run lists them.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Serialize;
use slath_db::ci_artifacts::Artifact;
use slath_service::ci_artifacts::Content;
use utoipa::ToSchema;

use super::ci_runs::AttemptQuery;
use super::request::Query;
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::ranges::Served;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// Files that a job has kept.
#[derive(Serialize, ToSchema)]
pub struct CiArtifact {
    /// Its content is at `…/runs/{number}/artifacts/{name}`.
    pub name: String,
    /// The name of the file if it's just one. Otherwise it's a ZIP file.
    pub file: Option<String>,
    pub size: i64,
    pub sha256: String,
    /// The `id` of the job that made it.
    pub job: String,
    pub created_at: String,
    /// It's removed then, or before if the repository needs the room.
    pub expires_at: String,
}

impl From<Artifact> for CiArtifact {
    fn from(artifact: Artifact) -> Self {
        Self {
            name: artifact.name,
            file: artifact.file,
            size: artifact.size,
            sha256: artifact.sha256,
            job: artifact.job,
            created_at: Time::from(artifact.created_at).iso,
            expires_at: Time::from(artifact.expires_at).iso,
        }
    }
}

/// The name that an artifact is saved as.
pub fn saved_as(artifact: &Artifact) -> String {
    let file = artifact.file.clone();
    file.unwrap_or_else(|| format!("{}.zip", artifact.name))
}

/// A download, whatever is in it: a job can put anything into a file.
pub async fn download(content: Content, headers: &HeaderMap) -> Result<Response, AppError> {
    let served = Served {
        bytes: 0..u64::try_from(content.artifact.size).unwrap_or(0),
        content_type: "application/octet-stream",
        download: Some(saved_as(&content.artifact)),
        file: Some(content.file),
        visibility: content.visibility,
        digest: None,
    };
    served.respond(headers).await
}

/// The content of an artifact: the file itself if it's just one, or a ZIP
/// file. `Range` gets a part of it.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/artifacts/{name}", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("name" = String, Path), AttemptQuery),
    responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 404, body = super::Problem), (status = 416, body = super::Problem)))]
pub async fn get_artifact(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number, name)): Path<(String, String, i32, String)>,
    Query(q): Query<AttemptQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let services = &state.services;
    let content = services.ci_artifact(&s, (&ns, &repo), (q.of(number), &name));
    download(content.await?, &headers).await
}

/// Deletes an artifact at once, for example since it has a secret in it.
/// Needs write access.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/artifacts/{name}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("name" = String, Path), AttemptQuery),
    responses((status = 204), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_artifact(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, name)): Path<(String, String, i32, String)>,
    Query(q): Query<AttemptQuery>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    services
        .remove_ci_artifact(&s, (&ns, &repo), (q.of(number), &name))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/runs/{number}/artifacts/{name}",
        Access::Resource,
        axum::routing::get(get_artifact).delete(delete_artifact),
    )
}
