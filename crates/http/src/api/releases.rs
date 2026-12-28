// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `…/releases`: preparing releases as drafts, publishing, and withdrawing
//! them.

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use slath_core::authz::{Action, Subject};
use slath_core::ids::ReleaseId;
use slath_db::releases::Asset;
use slath_service::releases::{AssetInput, ReleaseChange, ReleaseInput, Released, Seen, Which};
use utoipa::{IntoParams, ToSchema};

use super::request::{Json, Query};
use super::support::{PageParams, body_for, page, strict_body};
use super::{ApiSubject, ApiUser, TextOrigin};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::runner_api::{announced, receive};
use crate::ui::Time;
use crate::ui::releases::send;

/// A tag with notes and files.
#[derive(Serialize, ToSchema)]
#[schema(as = Release)]
pub struct ReleaseJson {
    pub id: String,
    pub tag: String,
    /// The commit that the tag led to when the draft was made. A published
    /// release keeps it, whatever happens to the tag.
    pub commit: String,
    pub title: String,
    /// Markdown.
    pub notes: String,
    /// Always `true`: people and bots wrote the texts and names.
    pub untrusted_content: bool,
    pub origin: TextOrigin,
    pub prerelease: bool,
    /// `draft`: only those see it who can write. `published`: its tag,
    /// commit, and files stay as they are. `withdrawn`: its files are gone.
    pub state: String,
    pub assets: Vec<ReleaseAsset>,
    /// Null if a CI job made it, or if the account is gone.
    pub author: Option<String>,
    pub created_at: String,
    pub published_at: Option<String>,
    pub published_by: Option<String>,
    /// The number of the CI run that published it, if it was one.
    pub published_run: Option<i32>,
    /// When its title or notes last changed after it was published.
    pub corrected_at: Option<String>,
    pub withdrawn_at: Option<String>,
    pub withdrawn_by: Option<String>,
    pub withdrawn_reason: Option<String>,
}

/// A file of a release.
#[derive(Serialize, ToSchema)]
pub struct ReleaseAsset {
    /// Its content is at `…/releases/{id}/assets/{name}`.
    pub name: String,
    pub size: i64,
    pub sha256: String,
}

impl From<Asset> for ReleaseAsset {
    fn from(asset: Asset) -> Self {
        Self {
            name: asset.name,
            size: asset.size,
            sha256: asset.sha256,
        }
    }
}

impl From<Released> for ReleaseJson {
    fn from(Released { release, assets }: Released) -> Self {
        let time = |at: Option<_>| at.map(|at| Time::from(at).iso);
        Self {
            id: release.id.to_string(),
            tag: release.tag,
            commit: release.commit_oid,
            title: release.title,
            notes: release.notes,
            untrusted_content: true,
            origin: release.origin.into(),
            prerelease: release.is_prerelease,
            state: release.state,
            assets: assets.into_iter().map(ReleaseAsset::from).collect(),
            author: release.author,
            created_at: Time::from(release.created_at).iso,
            published_at: time(release.published_at),
            published_by: release.published_by,
            published_run: release.published_run,
            corrected_at: time(release.corrected_at),
            withdrawn_at: time(release.withdrawn_at),
            withdrawn_by: release.withdrawn_by,
            withdrawn_reason: release.withdrawn_reason,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct ReleaseList {
    pub items: Vec<ReleaseJson>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseFilter {
    /// Those that are published or withdrawn.
    #[default]
    Published,
    /// For those who can write.
    Draft,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReleaseQuery {
    #[serde(default)]
    pub state: ReleaseFilter,
}

/// Reads a body once the caller may do `action`, and the release is there.
async fn body_of<T: DeserializeOwned>(
    state: &AppState,
    s: &Subject,
    (of, id): ((&str, &str), &str),
    action: Action,
    body: serde_json::Value,
) -> Result<(ReleaseId, T), AppError> {
    let services = &state.services;
    services.repo_access(s, of.0, of.1, action).await?;
    let id = parsed(id)?;
    services.release(s, of, Which::Id(id)).await?;
    Ok((id, strict_body(body)?))
}

fn parsed(id: &str) -> Result<ReleaseId, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

/// The releases of a repository, the newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/releases", tag = "releases", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ReleaseQuery, PageParams),
    responses((status = 200, body = ReleaseList), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_releases(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<ReleaseQuery>,
    Query(p): Query<PageParams>,
    uri: Uri,
) -> Result<Response, AppError> {
    let limit = p.limit(state.config.limits.api_page_max);
    let offset = p.offset(&state)?;
    let drafts = q.state == ReleaseFilter::Draft;
    let found = state
        .services
        .releases(&s, (&ns, &repo), drafts, (offset, limit + 1))
        .await?;
    let items: Vec<ReleaseJson> = found.into_iter().map(ReleaseJson::from).collect();
    Ok(page(&state, &uri, items, offset, limit))
}

async fn one(
    state: &AppState,
    s: &Subject,
    of: (&str, &str),
    which: Which<'_>,
) -> Result<Json<ReleaseJson>, AppError> {
    let (_, found) = state.services.release(s, of, which).await?;
    Ok(Json(found.into()))
}

/// One release.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/releases/{id}", tag = "releases", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 200, body = ReleaseJson), (status = 404, body = super::Problem)))]
pub async fn get_release(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<Json<ReleaseJson>, AppError> {
    one(&state, &s, (&ns, &repo), Which::Id(parsed(&id)?)).await
}

/// The newest published release that isn't a prerelease.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/releases/latest", tag = "releases", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = ReleaseJson), (status = 404, body = super::Problem)))]
pub async fn latest_release(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<ReleaseJson>, AppError> {
    one(&state, &s, (&ns, &repo), Which::Latest).await
}

/// The release of a tag, whose name can have slashes.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/releases/tags/{tag}", tag = "releases", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("tag" = String, Path)),
    responses((status = 200, body = ReleaseJson), (status = 404, body = super::Problem)))]
pub async fn release_of_tag(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, tag)): Path<(String, String, String)>,
) -> Result<Json<ReleaseJson>, AppError> {
    one(&state, &s, (&ns, &repo), Which::Tag(&tag)).await
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewReleaseBody {
    /// The name of a tag that's there. It never gets another release, unless
    /// this one is deleted while it's a draft.
    pub tag: String,
    /// The name of the tag if there's none.
    #[serde(default)]
    pub title: String,
    /// Markdown.
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub prerelease: bool,
    /// Publishes it at once, without files.
    #[serde(default)]
    pub publish: bool,
}

/// Creates a release as a draft. Add its files, then publish it.
///
/// Needs write access. A CI job can do it if its run is trusted, its
/// permissions have `contents: write`, and only people have had a part in
/// its code.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/releases", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewReleaseBody,
    responses((status = 201, body = ReleaseJson), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_release(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<ReleaseJson>), AppError> {
    let of = (ns.as_str(), repo.as_str());
    let body: NewReleaseBody = body_for(&state, &s, of, Action::ReleaseWrite, body).await?;
    let new = ReleaseInput {
        tag: body.tag,
        title: body.title,
        notes: body.notes,
        is_prerelease: body.prerelease,
    };
    let services = &state.services;
    let made = if body.publish {
        services.release_at_once(&s, of, &new).await?
    } else {
        services.create_release(&s, of, &new).await?
    };
    Ok((StatusCode::CREATED, Json(made.into())))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleasePatch {
    pub title: Option<String>,
    pub notes: Option<String>,
    /// Only while it's a draft.
    pub prerelease: Option<bool>,
}

/// Changes the title or notes. Once it's published, that's for people, and
/// the release says when they were corrected.
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/releases/{id}", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = ReleasePatch,
    responses((status = 200, body = ReleaseJson), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_release(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ReleaseJson>, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let action = Action::ReleaseWrite;
    let (id, body): (_, ReleasePatch) = body_of(&state, &s, (of, &id), action, body).await?;
    let change = ReleaseChange {
        title: body.title,
        notes: body.notes,
        is_prerelease: body.prerelease,
    };
    let changed = state.services.update_release(&s, of, id, &change);
    Ok(Json(changed.await?.into()))
}

/// Deletes a draft. What's published can only be withdrawn.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/releases/{id}", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn delete_release(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    services
        .delete_draft(&s, (&ns, &repo), parsed(&id)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AssetQuery {
    /// The SHA-256 of the file. If something else arrives, it isn't kept.
    pub sha256: Option<String>,
}

/// Adds a file to a draft. The body is the file as it is.
///
/// The name has up to 200 characters, and is the last part of the file's
/// address. Sending the same file again changes nothing, so it's safe to
/// retry. Another file with the name isn't replaced: remove it first.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/releases/{id}/assets/{name}", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("name" = String, Path), AssetQuery),
    request_body(content = String, content_type = "application/octet-stream", description = "The file."),
    responses((status = 201, body = ReleaseAsset), (status = 400, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_asset(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, name)): Path<(String, String, String, String)>,
    Query(q): Query<AssetQuery>,
    body: Body,
) -> Result<(StatusCode, Json<ReleaseAsset>), AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    let new = AssetInput {
        name,
        sha256: q.sha256,
    };
    let services = &state.services;
    let size = announced(&body)?;
    let writer = services
        .asset_writer(&s, of, id, (&new, Some(size)))
        .await?;
    let content = receive(writer, body).await?;
    let asset = services.add_asset(&s, of, id, (&new, content)).await?;
    Ok((StatusCode::CREATED, Json(asset.into())))
}

/// The content of a file. `Range` gets a part of it, and its SHA-256 is its
/// `ETag`. Once the release is withdrawn, it's `410`.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/releases/{id}/assets/{name}", tag = "releases", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("name" = String, Path)),
    responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 304), (status = 404, body = super::Problem), (status = 410, body = super::Problem), (status = 416, body = super::Problem)))]
pub async fn get_asset(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, id, name)): Path<(String, String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let which = Which::Id(parsed(&id)?);
    let services = &state.services;
    let found = services.asset_content(&s, (&ns, &repo), which, &name);
    send(found.await?, &headers).await
}

/// Removes a file from a draft.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/releases/{id}/assets/{name}", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn delete_asset(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id, name)): Path<(String, String, String, String)>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    services
        .remove_asset(&s, (&ns, &repo), parsed(&id)?, &name)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishBody {
    /// All files that the draft should have, and an empty list for none.
    pub expected_assets: Vec<ExpectedAsset>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectedAsset {
    pub name: String,
    pub sha256: String,
}

/// Publishes a draft. After that, its tag, commit, and files stay as they
/// are.
///
/// If the draft has other files than you expect, somebody has changed it,
/// and nothing happens (`409`, `assets_differ`). The same if its tag is gone
/// or points elsewhere (`409`, `tag_moved`). For people with write access,
/// and for CI jobs whose code comes from people only, not for bots.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/releases/{id}/publish", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = PublishBody,
    responses((status = 200, body = ReleaseJson), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn publish_release(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ReleaseJson>, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let action = Action::ReleasePublish;
    let (id, body): (_, PublishBody) = body_of(&state, &s, (of, &id), action, body).await?;
    let files: Vec<(String, String)> = body
        .expected_assets
        .into_iter()
        .map(|asset| (asset.name, asset.sha256))
        .collect();
    let seen = Seen::Files(&files);
    let published = state.services.publish_release(&s, of, id, seen);
    Ok(Json(published.await?.into()))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WithdrawBody {
    /// Everybody who sees the release sees it. Up to 1000 characters.
    pub reason: String,
}

/// Withdraws a published release: its files are removed, and their
/// addresses answer `410`. It stays listed, and its tag never gets another
/// release. For people with the maintain role.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/releases/{id}/withdraw", tag = "releases", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = WithdrawBody,
    responses((status = 200, body = ReleaseJson), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn withdraw_release(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ReleaseJson>, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let action = Action::ReleaseWithdraw;
    let (id, body): (_, WithdrawBody) = body_of(&state, &s, (of, &id), action, body).await?;
    let withdrawn = state.services.withdraw_release(&s, of, id, &body.reason);
    Ok(Json(withdrawn.await?.into()))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post, put};
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases",
            Access::Resource,
            get(list_releases).post(create_release),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/latest",
            Access::Resource,
            get(latest_release),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/tags/{*rest}",
            Access::Resource,
            get(release_of_tag),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/{id}",
            Access::Resource,
            get(get_release)
                .patch(update_release)
                .delete(delete_release),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/{id}/assets/{name}",
            Access::Resource,
            put(put_asset)
                .layer(DefaultBodyLimit::disable())
                .get(get_asset)
                .delete(delete_asset),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/{id}/publish",
            Access::Resource,
            post(publish_release),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/releases/{id}/withdraw",
            Access::Resource,
            post(withdraw_release),
        )
}
