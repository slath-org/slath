// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/ci/caches`: what CI jobs keep for later runs.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use slath_db::ci_caches::Entry;
use utoipa::ToSchema;

use super::ApiUser;
use super::request::Query;
use super::support::{PageParams, page_of};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// An entry of the cache that `actions/cache` saves and restores.
#[derive(Serialize, ToSchema)]
pub struct CiCache {
    pub id: String,
    pub key: String,
    /// The full name of the branch or tag whose runs made it. Runs read the
    /// entries of their own branch, of the branch that their merge request
    /// is for, and of the default branch.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Made by a run with code that nobody with write access has pushed. No
    /// other run than such ones of the same branch or merge request reads
    /// it.
    pub is_external: bool,
    pub size: i64,
    pub created_at: String,
    /// When a job last restored it, give or take an hour.
    pub used_at: String,
}

impl From<Entry> for CiCache {
    fn from(entry: Entry) -> Self {
        Self {
            id: entry.id.to_string(),
            key: entry.key,
            ref_name: String::from_utf8_lossy(&entry.ref_name).into_owned(),
            is_external: entry.is_external,
            size: entry.size,
            created_at: crate::ui::Time::from(entry.created_at).iso,
            used_at: crate::ui::Time::from(entry.used_at).iso,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct CiCachePage {
    pub items: Vec<CiCache>,
    pub next_cursor: Option<String>,
}

/// The entries in a repository's CI cache, the last used first. Needs write access.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/ci/caches", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), PageParams),
    responses((status = 200, body = CiCachePage), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_caches(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let caches = state.services.ci_caches(&s, (&ns, &repo), (offset, limit));
    let (caches, more) = caches.await?;
    let caches: Vec<CiCache> = caches.into_iter().map(Into::into).collect();
    Ok(page_of(&state, &uri, caches, offset, limit, more))
}

/// Deletes all entries of a repository's CI cache. Later runs do without and save new ones. Needs write access.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/ci/caches", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_caches(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    services.remove_ci_caches(&s, (&ns, &repo), None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes one entry of a repository's CI cache, for example since it's broken or has a secret in it. Needs write access.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/ci/caches/{id}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_cache(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, cache)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    let only = Some(cache.as_str());
    services.remove_ci_caches(&s, (&ns, &repo), only).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/caches",
            Access::Resource,
            axum::routing::get(list_caches).delete(delete_caches),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/caches/{id}",
            Access::Resource,
            axum::routing::delete(delete_cache),
        )
}
