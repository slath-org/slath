// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/ci/secrets`, `…/ci/variables`, and the same of
//! organizations.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use serde::{Deserialize, Serialize};
use slath_core::Secret;
use slath_core::authz::Subject;
use slath_db::ci_values::SecretRepos;
use slath_service::ci_values::{SecretChange, ValueOwner};
use utoipa::ToSchema;

use super::ApiUser;
use super::request::Json;
use super::support::strict_body;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A secret of CI, without its value: nothing but a job can read that.
#[derive(Serialize, ToSchema)]
pub struct CiSecret {
    pub name: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCiSecret {
    /// Values of fewer than four characters can't be hidden in logs.
    #[schema(value_type = String)]
    pub value: Secret<String>,
}

/// The repositories of an organization that get a secret: `"all"`, later
/// ones included, or a list of names.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(untagged, expecting = "expected \"all\" or a list of names")]
pub enum CiSecretRepositories {
    All(AllRepositories),
    Chosen(Vec<String>),
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AllRepositories {
    All,
}

/// A secret of an organization's CI, without its value.
#[derive(Serialize, ToSchema)]
pub struct OrgCiSecret {
    pub name: String,
    /// When its value was set.
    pub updated_at: String,
    pub repositories: CiSecretRepositories,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetOrgCiSecret {
    /// Values of fewer than four characters can't be hidden in logs.
    /// Without one, the secret keeps the value it has.
    #[schema(value_type = Option<String>)]
    pub value: Option<Secret<String>>,
    /// Who gets it, since everyone who can push there can read it in a job.
    /// A new secret needs this; another one keeps its choice without it.
    pub repositories: Option<CiSecretRepositories>,
}

#[derive(Serialize, ToSchema)]
pub struct CiVariable {
    pub name: String,
    pub value: String,
    /// Whether runs with code that nobody with write access has pushed get
    /// it too.
    pub expose_to_external: bool,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCiVariable {
    pub value: String,
    #[serde(default)]
    pub expose_to_external: bool,
}

/// It keeps the request's digest, which a short value could be guessed
/// from, out of what's stored for `Idempotency-Key`.
fn secret_is_set() -> Response {
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    (StatusCode::NO_CONTENT, no_store).into_response()
}

async fn variables(
    state: &AppState,
    s: &Subject,
    of: ValueOwner<'_>,
) -> Result<Json<Vec<CiVariable>>, AppError> {
    let variables = state.services.ci_variables(s, of).await?;
    let variables = variables.into_iter().map(|variable| CiVariable {
        name: variable.name,
        value: variable.value,
        expose_to_external: variable.expose_to_external,
        updated_at: crate::ui::Time::from(variable.updated_at).iso,
    });
    Ok(Json(variables.collect()))
}

async fn set_variable(
    state: &AppState,
    s: &Subject,
    of: ValueOwner<'_>,
    name: &str,
    body: serde_json::Value,
) -> Result<StatusCode, AppError> {
    state.services.ci_value_owner(s, of).await?;
    let body: SetCiVariable = strict_body(body)?;
    let variable = (name, body.value.as_str(), body.expose_to_external);
    state.services.set_ci_variable(s, of, variable).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The secrets that a repository's CI jobs can use (admins). Only the names: nobody can read a value again.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/ci/secrets", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<CiSecret>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_repo_ci_secrets(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<CiSecret>>, AppError> {
    let of = ValueOwner::Repo(&ns, &repo);
    let secrets = state.services.ci_secrets(&s, of).await?;
    let secrets = secrets.into_iter().map(|secret| CiSecret {
        name: secret.name,
        updated_at: crate::ui::Time::from(secret.updated_at).iso,
    });
    Ok(Json(secrets.collect()))
}

/// Sets a secret that a repository's CI jobs can use (admins).
/// A repository's comes before one of its organization with the same name.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/ci/secrets/{name}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)), request_body = SetCiSecret,
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn set_repo_ci_secret(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Response, AppError> {
    let of = ValueOwner::Repo(&ns, &repo);
    state.services.ci_value_owner(&s, of).await?;
    let body: SetCiSecret = strict_body(body)?;
    let change = SecretChange {
        value: Some(&body.value),
        repos: None,
    };
    state.services.set_ci_secret(&s, of, &name, change).await?;
    Ok(secret_is_set())
}

/// Deletes a secret that a repository's CI jobs can use (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/ci/secrets/{name}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_repo_ci_secret(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let of = ValueOwner::Repo(&ns, &repo);
    state.services.delete_ci_secret(&s, of, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The variables that a repository's CI jobs can use (admins).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/ci/variables", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<CiVariable>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_repo_ci_variables(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<CiVariable>>, AppError> {
    variables(&state, &s, ValueOwner::Repo(&ns, &repo)).await
}

/// Sets a variable that a repository's CI jobs can use (admins).
/// A repository's comes before one of its organization with the same name.
#[utoipa::path(put, path = "/api/v1/repos/{ns}/{repo}/ci/variables/{name}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)), request_body = SetCiVariable,
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn set_repo_ci_variable(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<StatusCode, AppError> {
    set_variable(&state, &s, ValueOwner::Repo(&ns, &repo), &name, body).await
}

/// Deletes a variable that a repository's CI jobs can use (admins).
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/ci/variables/{name}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_repo_ci_variable(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let of = ValueOwner::Repo(&ns, &repo);
    state.services.delete_ci_variable(&s, of, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The secrets of an organization for the CI jobs of its repositories (owners), and which ones get them. Nobody can read a value again.
#[utoipa::path(get, path = "/api/v1/orgs/{org}/ci/secrets", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path)),
    responses((status = 200, body = Vec<OrgCiSecret>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_org_ci_secrets(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(org): Path<String>,
) -> Result<Json<Vec<OrgCiSecret>>, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    let secrets = state.services.ci_secrets(&s, ValueOwner::Org(org)).await?;
    let secrets = secrets.into_iter().map(|secret| OrgCiSecret {
        name: secret.name,
        updated_at: crate::ui::Time::from(secret.updated_at).iso,
        repositories: match secret.repos {
            Some(SecretRepos::All) => CiSecretRepositories::All(AllRepositories::All),
            Some(SecretRepos::Chosen(names)) => CiSecretRepositories::Chosen(names),
            None => CiSecretRepositories::Chosen(Vec::new()),
        },
    });
    Ok(Json(secrets.collect()))
}

/// Sets a secret of an organization for the CI jobs of the repositories chosen here (owners).
/// A repository's own with the same name comes first.
#[utoipa::path(put, path = "/api/v1/orgs/{org}/ci/secrets/{name}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)), request_body = SetOrgCiSecret,
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn set_org_ci_secret(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, name)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Response, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    let of = ValueOwner::Org(org);
    state.services.ci_value_owner(&s, of).await?;
    let body: SetOrgCiSecret = strict_body(body)?;
    let change = SecretChange {
        value: body.value.as_ref(),
        repos: body.repositories.map(|repos| match repos {
            CiSecretRepositories::All(_) => SecretRepos::All,
            CiSecretRepositories::Chosen(names) => SecretRepos::Chosen(names),
        }),
    };
    state.services.set_ci_secret(&s, of, &name, change).await?;
    Ok(secret_is_set())
}

/// Deletes a secret of an organization (owners).
#[utoipa::path(delete, path = "/api/v1/orgs/{org}/ci/secrets/{name}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_org_ci_secret(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    let of = ValueOwner::Org(org);
    state.services.delete_ci_secret(&s, of, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The variables that the CI jobs of all repositories of an organization can use (owners).
#[utoipa::path(get, path = "/api/v1/orgs/{org}/ci/variables", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path)),
    responses((status = 200, body = Vec<CiVariable>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_org_ci_variables(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(org): Path<String>,
) -> Result<Json<Vec<CiVariable>>, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    variables(&state, &s, ValueOwner::Org(org)).await
}

/// Sets a variable that the CI jobs of all repositories of an organization can use (owners).
/// A repository's own with the same name comes first.
#[utoipa::path(put, path = "/api/v1/orgs/{org}/ci/variables/{name}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)), request_body = SetCiVariable,
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn set_org_ci_variable(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, name)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<StatusCode, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    set_variable(&state, &s, ValueOwner::Org(org), &name, body).await
}

/// Deletes a variable that the CI jobs of all repositories of an organization can use (owners).
#[utoipa::path(delete, path = "/api/v1/orgs/{org}/ci/variables/{name}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("name" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_org_ci_variable(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    let of = ValueOwner::Org(org);
    state.services.delete_ci_variable(&s, of, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/secrets",
            Access::Resource,
            get(list_repo_ci_secrets),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/secrets/{name}",
            Access::Resource,
            put(set_repo_ci_secret).delete(delete_repo_ci_secret),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/variables",
            Access::Resource,
            get(list_repo_ci_variables),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/variables/{name}",
            Access::Resource,
            put(set_repo_ci_variable).delete(delete_repo_ci_variable),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/secrets",
            Access::Resource,
            get(list_org_ci_secrets),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/secrets/{name}",
            Access::Resource,
            put(set_org_ci_secret).delete(delete_org_ci_secret),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/variables",
            Access::Resource,
            get(list_org_ci_variables),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/variables/{name}",
            Access::Resource,
            put(set_org_ci_variable).delete(delete_org_ci_variable),
        )
}
