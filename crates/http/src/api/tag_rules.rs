// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/tag-rules`: who may create, and who may move or
//! delete, the tags matching a pattern (repository admins).

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::ApiUser;
use super::request::Json;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A tag rule.
#[derive(Serialize, ToSchema)]
pub struct TagRuleBody {
    pub id: String,
    /// A glob on the short tag name: `*` matches any characters except
    /// `/`.
    pub pattern: String,
    /// Who may create matching tags: `write`, `maintain`, `admin`, or
    /// `nobody`.
    pub create_role: String,
    /// Who may move or delete them: `maintain`, `admin`, or `nobody`.
    pub change_role: String,
    /// Nobody may move or delete matching tags (`change_role` is
    /// `nobody`).
    pub immutable: bool,
    /// Teams (`org/team`) whose members may also do what the roles allow
    /// to anyone.
    pub teams: Vec<String>,
}

impl From<slath_service::tag_rules::TagRuleView> for TagRuleBody {
    fn from(v: slath_service::tag_rules::TagRuleView) -> Self {
        Self {
            id: v.rule.id.to_string(),
            immutable: v.immutable(),
            pattern: v.rule.pattern,
            create_role: v.rule.create_role,
            change_role: v.rule.change_role,
            teams: v.teams,
        }
    }
}

/// Every field is optional in the JSON so that authorization runs before
/// validation.
#[derive(Deserialize, ToSchema)]
pub struct PostTagRule {
    #[serde(default)]
    pub pattern: String,
    /// `write` (default), `maintain`, `admin`, or `nobody`.
    #[serde(default = "write")]
    pub create_role: String,
    /// `maintain` (default), `admin`, or `nobody` (immutable tags).
    #[serde(default = "maintain")]
    pub change_role: String,
    /// Teams of the repository's organization, as `org/team`.
    #[serde(default)]
    pub teams: Vec<String>,
}

fn write() -> String {
    "write".to_owned()
}

fn maintain() -> String {
    "maintain".to_owned()
}

/// A repository's tag rules (admins).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/tag-rules", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<TagRuleBody>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_tag_rules(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<TagRuleBody>>, AppError> {
    let rules = state.services.tag_rules(&s, &ns, &repo).await?;
    Ok(Json(rules.into_iter().map(Into::into).collect()))
}

/// Creates a tag rule, or replaces the rule for its pattern (admins).
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/tag-rules", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = PostTagRule,
    responses((status = 200, body = TagRuleBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn post_tag_rule(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(p): Json<PostTagRule>,
) -> Result<Json<TagRuleBody>, AppError> {
    let id = state
        .services
        .set_tag_rule(
            &s,
            &ns,
            &repo,
            slath_service::tag_rules::TagRuleInput {
                pattern: p.pattern,
                create_role: p.create_role,
                change_role: p.change_role,
                teams: p.teams,
            },
        )
        .await?;
    let rule = state
        .services
        .tag_rules(&s, &ns, &repo)
        .await?
        .into_iter()
        .find(|r| r.rule.id == id)
        .ok_or_else(AppError::not_found)?;
    Ok(Json(rule.into()))
}

/// Removes a tag rule (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/tag-rules/{id}", tag = "repos", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_tag_rule(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let id = id.parse().map_err(|_| AppError::not_found())?;
    state.services.delete_tag_rule(&s, &ns, &repo, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/tag-rules",
            Access::Resource,
            axum::routing::get(list_tag_rules).post(post_tag_rule),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/tag-rules/{id}",
            Access::Resource,
            axum::routing::delete(delete_tag_rule),
        )
}
