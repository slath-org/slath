// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/{ns}/{repo}/releases`: the files of releases at addresses that never
//! give anything else, and the feed that programs read to find updates.

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use slath_service::releases::{AssetContent, Which, asset_path, release_path};
use slath_service::repos::RepoAccess;

use super::Time;
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::ranges::Served;
use crate::routes::{Access, RouteExt};

/// A file of a release, always as a download.
pub(crate) async fn send(
    (a, content): (RepoAccess, AssetContent),
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    let (file, asset) = match content {
        AssetContent::There { file, asset } => (file, asset),
        AssetContent::Withdrawn => {
            let gone = AppError::with_code(StatusCode::GONE, "removed", "File withdrawn");
            return Err(gone.detail("Its release was withdrawn. The release says why."));
        }
    };
    let served = Served {
        file: Some(file),
        bytes: 0..u64::try_from(asset.size).unwrap_or(0),
        content_type: "application/octet-stream",
        download: Some(asset.name),
        visibility: a.repo.visibility,
        digest: Some(asset.sha256),
    };
    served.respond(headers).await
}

/// `GET …/releases/download/{tag}/{name}`: a tag can have slashes, a name
/// can't.
async fn download(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, rest)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (tag, name) = rest.rsplit_once('/').ok_or_else(AppError::not_found)?;
    let subject = session.subject();
    let which = Which::Published(tag);
    let services = &state.services;
    let found = services.asset_content(&subject, (&ns, &repo), which, name);
    send(found.await?, &headers).await
}

/// A release as programs know it from GitHub's list of releases.
#[derive(Serialize)]
struct Entry {
    tag_name: String,
    name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    published_at: String,
    assets: Vec<File>,
}

#[derive(Serialize)]
struct File {
    name: String,
    size: i64,
    digest: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct FeedQuery {
    #[serde(default)]
    prereleases: bool,
}

/// `GET …/releases/feed.json`: the newest published releases, without their
/// notes, so that it stays small.
async fn feed(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<FeedQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let found = services.release_feed(&subject, (&ns, &repo), q.prereleases);
    let (a, releases) = found.await?;
    let origin = state.config.server.public_url.origin();
    let entries: Vec<Entry> = releases
        .into_iter()
        .map(|(release, assets)| Entry {
            html_url: format!("{origin}{}", release_path(&a.repo, &release.tag)),
            assets: assets
                .into_iter()
                .map(|asset| File {
                    browser_download_url: format!(
                        "{origin}{}",
                        asset_path(&a.repo, &release.tag, &asset.name)
                    ),
                    name: asset.name,
                    size: asset.size,
                    digest: format!("sha256:{}", asset.sha256),
                })
                .collect(),
            tag_name: release.tag,
            name: release.title,
            draft: false,
            prerelease: release.is_prerelease,
            published_at: Time::from(release.published_at).iso,
        })
        .collect();
    let mut res = axum::Json(entries).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/{ns}/{repo}/releases/feed.json",
            Access::Resource,
            get(feed),
        )
        .route_as(
            "/{ns}/{repo}/releases/download/{*rest}",
            Access::Resource,
            get(download),
        )
}
