// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners as their admins see them. What runners themselves call is in
//! [`crate::runner_api`].

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use serde::{Deserialize, Serialize};
use slath_core::authz::Subject;
use slath_core::ids::RunnerId;
use slath_db::runners::Listed;
use slath_runner_protocol::{Check, CheckStatus, Containers};
use slath_service::runner_about;
use slath_service::runners::{RunnerChange, RunnerScope};
use utoipa::ToSchema;

use super::ApiUser;
use super::request::{Json, OptionalJson};
use super::support::strict_body;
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

/// What the new runner may do.
#[derive(Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRunnerRegistration {
    /// Gives it code from people without write access, too, if it runs jobs
    /// in containers. That's for machines that are there for one job, which
    /// nobody could allow it in time.
    #[serde(default)]
    pub accept_external_jobs: bool,
}

/// A machine that runs CI jobs.
#[derive(Serialize, ToSchema)]
pub struct CiRunner {
    pub id: String,
    pub name: String,
    pub labels: Vec<String>,
    /// `container` or `host`, which is directly on its machine. It can't
    /// change.
    pub mode: String,
    /// Whether it's gone after one job.
    pub ephemeral: bool,
    pub os: String,
    pub arch: String,
    pub version: String,
    /// Whether it's older than the server.
    pub is_outdated: bool,
    /// Whether it gets jobs with code that nobody with write access has
    /// pushed. Only for runners that use containers.
    pub accept_external_jobs: bool,
    /// Whether it's on the same machine as the server. Then it never gets
    /// such jobs, and none at all if it doesn't use containers.
    pub is_next_to_server: bool,
    /// A disabled one finishes its jobs and gets no new ones.
    pub disabled: bool,
    /// Whether anything was heard of it lately.
    pub is_online: bool,
    pub running_jobs: i64,
    /// How many it runs at once. It tells this and what follows each time it
    /// starts; only its machine can change it.
    pub max_jobs: Option<u32>,
    pub containers: Option<CiRunnerContainers>,
    /// What the last `slath-runner doctor` found.
    pub checks: Vec<CiRunnerCheck>,
    pub checked_at: Option<String>,
    pub created_at: String,
    pub last_seen_at: Option<String>,
}

/// How a runner keeps jobs apart, and what each may use.
#[derive(Serialize, ToSchema)]
pub struct CiRunnerContainers {
    /// `Podman` or `Docker`.
    pub engine: String,
    pub engine_version: String,
    /// Whether the engine works without root's rights on the machine.
    pub is_rootless: bool,
    /// For jobs that name none.
    pub image: String,
    pub memory_bytes: u64,
    /// Thousandths of a processor.
    pub cpu_millis: u64,
    pub processes: u32,
    pub disk_bytes: u64,
    /// Whether package managers and databases can change users.
    pub may_change_users: bool,
    /// Whether jobs can build images. That includes changing users.
    pub may_build_images: bool,
}

#[derive(Serialize, ToSchema)]
pub struct CiRunnerCheck {
    /// The guide says what each code means.
    pub code: String,
    /// `ok`, `warn`, or `fail`.
    pub status: String,
}

impl From<Containers> for CiRunnerContainers {
    fn from(containers: Containers) -> Self {
        Self {
            engine: containers.engine,
            engine_version: containers.version,
            is_rootless: containers.is_rootless,
            image: containers.image,
            memory_bytes: containers.memory_bytes,
            cpu_millis: containers.cpu_millis,
            processes: containers.processes,
            disk_bytes: containers.disk_bytes,
            may_change_users: containers.may_change_users,
            may_build_images: containers.may_build_images,
        }
    }
}

impl From<Check> for CiRunnerCheck {
    fn from(check: Check) -> Self {
        let status = match check.status {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
        };
        Self {
            code: check.code,
            status: status.to_owned(),
        }
    }
}

/// What's left out stays as it is.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCiRunner {
    pub accept_external_jobs: Option<bool>,
    pub disabled: Option<bool>,
}

fn shown(state: &AppState, listed: Listed) -> CiRunner {
    let is_online = state.services.is_online(&listed.runner);
    let time = |at| crate::ui::Time::from(at).iso;
    let about = runner_about::about(&listed);
    let checks = runner_about::checks(&listed);
    let r = listed.runner;
    CiRunner {
        id: r.id.to_string(),
        name: r.name,
        labels: r.labels,
        mode: r.mode,
        ephemeral: r.is_ephemeral,
        os: r.os,
        arch: r.arch,
        is_outdated: slath_service::updates::is_outdated(&r.version),
        version: r.version,
        accept_external_jobs: r.accepts_external,
        is_next_to_server: r.is_next_to_server,
        disabled: r.is_disabled,
        is_online,
        running_jobs: listed.running_jobs,
        max_jobs: about.as_ref().map(|about| about.jobs),
        containers: about.and_then(|about| about.containers).map(Into::into),
        checks: checks.into_iter().map(Into::into).collect(),
        checked_at: listed.checked_at.map(time),
        created_at: time(r.created_at),
        last_seen_at: r.last_seen_at.map(time),
    }
}

async fn list(
    state: &AppState,
    s: &Subject,
    of: RunnerScope<'_>,
) -> Result<Json<Vec<CiRunner>>, AppError> {
    let runners = state.services.ci_runners(s, of).await?;
    let runners = runners.into_iter().map(|runner| shown(state, runner));
    Ok(Json(runners.collect()))
}

fn runner_id(id: &str) -> Result<RunnerId, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

async fn update(
    state: &AppState,
    s: &Subject,
    of: RunnerScope<'_>,
    id: &str,
    body: serde_json::Value,
) -> Result<Json<CiRunner>, AppError> {
    // Whoever may not change it learns nothing from a wrong body.
    state.services.ci_runners(s, of).await?;
    // The body comes before the ID, so that every ID that isn't one of these
    // runners gets the same answer.
    let body: UpdateCiRunner = strict_body(body)?;
    let id = runner_id(id)?;
    let change = RunnerChange {
        accepts_external: body.accept_external_jobs,
        is_disabled: body.disabled,
    };
    let services = &state.services;
    let runner = services.update_ci_runner(s, of, id, change).await?;
    Ok(Json(shown(state, runner)))
}

async fn remove(
    state: &AppState,
    s: &Subject,
    of: RunnerScope<'_>,
    id: &str,
) -> Result<StatusCode, AppError> {
    state.services.ci_runners(s, of).await?;
    let id = runner_id(id)?;
    state.services.delete_ci_runner(s, of, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn create(
    state: &AppState,
    s: &Subject,
    scope: RunnerScope<'_>,
    body: Option<serde_json::Value>,
) -> Result<Response, AppError> {
    let services = &state.services;
    let wanted: NewRunnerRegistration = match body {
        Some(body) => {
            // Whoever may not make one learns nothing from a wrong body.
            services.ci_runners(s, scope).await?;
            strict_body(body)?
        }
        None => NewRunnerRegistration::default(),
    };
    let new = services.create_runner_registration(s, scope, wanted.accept_external_jobs);
    let new = new.await?;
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
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/ci/runners/registration-token", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = Option<NewRunnerRegistration>,
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn register_repo_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    OptionalJson(body): OptionalJson<serde_json::Value>,
) -> Result<Response, AppError> {
    create(&state, &s, RunnerScope::Repo(&ns, &repo), body).await
}

/// Makes a token with which one runner can register for all repositories of
/// an organization (owners).
#[utoipa::path(post, path = "/api/v1/orgs/{org}/ci/runners/registration-token", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path)), request_body = Option<NewRunnerRegistration>,
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn register_org_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(org): Path<String>,
    OptionalJson(body): OptionalJson<serde_json::Value>,
) -> Result<Response, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    create(&state, &s, RunnerScope::Org(org), body).await
}

/// Makes a token with which one runner can register for every repository of
/// the instance (site administrators).
#[utoipa::path(post, path = "/api/v1/admin/ci/runners/registration-token", tag = "ci", security(("token" = ["admin"])), request_body = Option<NewRunnerRegistration>,
    responses((status = 201, body = RunnerRegistration), (status = 401, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn register_instance_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    OptionalJson(body): OptionalJson<serde_json::Value>,
) -> Result<Response, AppError> {
    create(&state, &s, RunnerScope::Instance, body).await
}

/// The CI runners of a repository (admins). Those of its organization
/// and the instance aren't listed.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/ci/runners", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = Vec<CiRunner>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_repo_runners(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<Vec<CiRunner>>, AppError> {
    list(&state, &s, RunnerScope::Repo(&ns, &repo)).await
}

/// Changes a repository's runner: whether it gets new jobs, and external ones.
#[utoipa::path(patch, path = "/api/v1/repos/{ns}/{repo}/ci/runners/{id}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)), request_body = UpdateCiRunner,
    responses((status = 200, body = CiRunner), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_repo_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CiRunner>, AppError> {
    update(&state, &s, RunnerScope::Repo(&ns, &repo), &id, body).await
}

/// Removes a repository's runner and locks it out at once. Its jobs that had
/// started fail; others go to another runner.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/ci/runners/{id}", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_repo_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, id)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    remove(&state, &s, RunnerScope::Repo(&ns, &repo), &id).await
}

/// The CI runners for all repositories of an organization (owners).
#[utoipa::path(get, path = "/api/v1/orgs/{org}/ci/runners", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path)),
    responses((status = 200, body = Vec<CiRunner>), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_org_runners(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(org): Path<String>,
) -> Result<Json<Vec<CiRunner>>, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    list(&state, &s, RunnerScope::Org(org)).await
}

/// Changes an organization's runner: whether it gets new jobs, and external ones.
#[utoipa::path(patch, path = "/api/v1/orgs/{org}/ci/runners/{id}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("id" = String, Path)), request_body = UpdateCiRunner,
    responses((status = 200, body = CiRunner), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_org_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, id)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CiRunner>, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    update(&state, &s, RunnerScope::Org(org), &id, body).await
}

/// Removes an organization's runner and locks it out at once. Its jobs that had
/// started fail; others go to another runner.
#[utoipa::path(delete, path = "/api/v1/orgs/{org}/ci/runners/{id}", tag = "ci", security(("token" = ["user:write"])), params(("org" = String, Path), ("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_org_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((org, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let org = super::orgs::org_id(&state, &org).await?;
    remove(&state, &s, RunnerScope::Org(org), &id).await
}

/// The CI runners for every repository of the instance (site administrators).
#[utoipa::path(get, path = "/api/v1/admin/ci/runners", tag = "ci", security(("token" = ["admin"])),
    responses((status = 200, body = Vec<CiRunner>), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_instance_runners(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
) -> Result<Json<Vec<CiRunner>>, AppError> {
    list(&state, &s, RunnerScope::Instance).await
}

/// Changes a runner of the instance: whether it gets new jobs, and external ones.
#[utoipa::path(patch, path = "/api/v1/admin/ci/runners/{id}", tag = "ci", security(("token" = ["admin"])), params(("id" = String, Path)), request_body = UpdateCiRunner,
    responses((status = 200, body = CiRunner), (status = 401, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn update_instance_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CiRunner>, AppError> {
    update(&state, &s, RunnerScope::Instance, &id, body).await
}

/// Removes a runner of the instance and locks it out at once. Its jobs that had
/// started fail; others go to another runner.
#[utoipa::path(delete, path = "/api/v1/admin/ci/runners/{id}", tag = "ci", security(("token" = ["admin"])), params(("id" = String, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn delete_instance_runner(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    remove(&state, &s, RunnerScope::Instance, &id).await
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/runners",
            Access::Resource,
            get(list_repo_runners),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/ci/runners/{id}",
            Access::Resource,
            patch(update_repo_runner).delete(delete_repo_runner),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/runners",
            Access::Resource,
            get(list_org_runners),
        )
        .route_as(
            "/api/v1/orgs/{org}/ci/runners/{id}",
            Access::Resource,
            patch(update_org_runner).delete(delete_org_runner),
        )
        .route_as(
            "/api/v1/admin/ci/runners",
            Access::Resource,
            get(list_instance_runners),
        )
        .route_as(
            "/api/v1/admin/ci/runners/{id}",
            Access::Resource,
            patch(update_instance_runner).delete(delete_instance_runner),
        )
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
