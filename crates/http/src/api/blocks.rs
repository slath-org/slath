// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/user/blocks` and `/orgs/{org}/blocks`: accounts that can only read in
//! somebody's repositories.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use slath_core::authz::Subject;
use slath_db::blocks::Block;
use slath_service::blocks::BlockedFrom;
use utoipa::ToSchema;

use super::ApiUser;
use super::orgs::org_id;
use super::request::{OptionalJson, Query};
use super::support::{PageParams, page};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// A blocked account.
#[derive(Serialize, ToSchema)]
#[schema(as = Block)]
pub struct BlockJson {
    pub username: String,
    pub is_bot: bool,
    /// Who blocked it; null if that account is gone.
    pub blocked_by: Option<String>,
    /// Only those who manage the blocks see it.
    pub note: String,
    pub created_at: String,
}

impl From<Block> for BlockJson {
    fn from(block: Block) -> Self {
        Self {
            username: block.name,
            is_bot: block.is_bot,
            blocked_by: block.by,
            note: block.note,
            created_at: Time::from(block.since).iso,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct BlockPage {
    pub items: Vec<BlockJson>,
    pub next_cursor: Option<String>,
}

#[derive(Default, Deserialize, ToSchema)]
pub struct PutBlock {
    /// Why, for yourself and other owners; at most 500 characters.
    #[serde(default)]
    pub note: String,
}

async fn list(
    state: &AppState,
    subject: &Subject,
    from: BlockedFrom,
    uri: &Uri,
    p: &PageParams,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(state)?, p.limit(state.config.limits.api_page_max));
    let blocks = state.services.blocks(subject, from, (offset, limit + 1));
    let items: Vec<BlockJson> = blocks.await?.into_iter().map(Into::into).collect();
    Ok(page(state, uri, items, offset, limit))
}

/// The accounts you have blocked, the newest first.
#[utoipa::path(get, path = "/api/v1/user/blocks", tag = "user", security(("token" = ["user:read"])), params(PageParams),
    responses((status = 200, body = BlockPage), (status = 401, body = super::Problem), (status = 403, body = super::Problem)))]
pub async fn list_blocks(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    list(&state, &subject, BlockedFrom::Mine, &uri, &p).await
}

/// Blocks an account, or changes the note about it. It can only read in your
/// repositories, whatever its role there, and you hear nothing from it. Its
/// bots are blocked with it.
#[utoipa::path(put, path = "/api/v1/user/blocks/{name}", tag = "user", security(("token" = ["user:write"])), params(("name" = String, Path)), request_body(content = Option<PutBlock>),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_block(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path(name): Path<String>,
    OptionalJson(body): OptionalJson<PutBlock>,
) -> Result<StatusCode, AppError> {
    let note = body.unwrap_or_default().note;
    let services = &state.services;
    services
        .block(&subject, BlockedFrom::Mine, &name, &note)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ends a block. Its roles in your repositories count again.
#[utoipa::path(delete, path = "/api/v1/user/blocks/{name}", tag = "user", security(("token" = ["user:write"])), params(("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn delete_block(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path(name): Path<String>,
) -> Result<StatusCode, AppError> {
    let services = &state.services;
    services.unblock(&subject, BlockedFrom::Mine, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The accounts an organization has blocked (owners), the newest first.
#[utoipa::path(get, path = "/api/v1/orgs/{org}/blocks", tag = "orgs", security(("token" = ["user:read"])), params(("org" = String, Path), PageParams),
    responses((status = 200, body = BlockPage), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_org_blocks(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path(org): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let from = BlockedFrom::Org(org_id(&state, &org).await?);
    list(&state, &subject, from, &uri, &p).await
}

/// Blocks an account in an organization (owners), or changes the note about
/// it. It can only read in the organization's repositories, whatever its
/// role there. An owner can't be blocked.
#[utoipa::path(put, path = "/api/v1/orgs/{org}/blocks/{name}", tag = "orgs", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)), request_body(content = Option<PutBlock>),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn put_org_block(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((org, name)): Path<(String, String)>,
    OptionalJson(body): OptionalJson<PutBlock>,
) -> Result<StatusCode, AppError> {
    let from = BlockedFrom::Org(org_id(&state, &org).await?);
    let note = body.unwrap_or_default().note;
    state.services.block(&subject, from, &name, &note).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ends a block in an organization (owners).
#[utoipa::path(delete, path = "/api/v1/orgs/{org}/blocks/{name}", tag = "orgs", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn delete_org_block(
    State(state): State<AppState>,
    ApiUser(subject): ApiUser,
    Path((org, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let from = BlockedFrom::Org(org_id(&state, &org).await?);
    state.services.unblock(&subject, from, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, put};
    Router::new()
        .route_as("/api/v1/user/blocks", Access::Account, get(list_blocks))
        .route_as(
            "/api/v1/user/blocks/{name}",
            Access::Account,
            put(put_block).delete(delete_block),
        )
        .route_as(
            "/api/v1/orgs/{org}/blocks",
            Access::Resource,
            get(list_org_blocks),
        )
        .route_as(
            "/api/v1/orgs/{org}/blocks/{name}",
            Access::Resource,
            put(put_org_block).delete(delete_org_block),
        )
}
