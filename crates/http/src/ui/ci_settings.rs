// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What admins set up for CI: runners, and when runs start. A repository,
//! an organization, and the instance have one page for it.
//!
//! Every change asks for the password again if that was too long ago: jobs
//! hand secrets to runners, so whoever adds one can read them.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_core::ids::OrgId;
use slath_db::ci_settings::{Change, Settings};
use slath_db::orgs::NamespaceKind;
use slath_db::runners::Listed;
use slath_service::ci_values::ValueOwner;
use slath_service::repos::RepoAccess;
use slath_service::runners::{Registration, RunnerChange, RunnerScope};
use slath_service::{FieldError, ServiceError};

use super::repos::RepoHeader;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, Sudo};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Whose CI a page is about.
enum Place {
    Repo(Box<RepoAccess>),
    Org { name: String, id: OrgId },
    Instance,
}

impl Place {
    fn runners(&self) -> RunnerScope<'_> {
        match self {
            Self::Repo(a) => RunnerScope::Repo(&a.repo.namespace, &a.repo.name),
            Self::Org { id, .. } => RunnerScope::Org(*id),
            Self::Instance => RunnerScope::Instance,
        }
    }

    fn base(&self) -> String {
        match self {
            Self::Repo(a) => format!("/{}/{}/settings/ci", a.repo.namespace, a.repo.name),
            Self::Org { name, .. } => format!("/{name}/-/ci"),
            Self::Instance => "/-/admin/ci".to_owned(),
        }
    }

    const fn word(&self) -> &'static str {
        match self {
            Self::Repo(_) => "repository",
            Self::Org { .. } => "organization",
            Self::Instance => "instance",
        }
    }
}

/// These pages exist only for those who can change something there.
async fn repo_place(
    state: &AppState,
    s: &Subject,
    (ns, repo): (&str, &str),
) -> Result<Place, AppError> {
    let action = Action::RepoSettings;
    match state.services.repo_access(s, ns, repo, action).await {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        other => Ok(Place::Repo(Box::new(other?))),
    }
}

async fn org_place(state: &AppState, s: &Subject, org: &str) -> Result<Place, AppError> {
    let Some((name, NamespaceKind::Org(id))) = state.services.resolve_namespace(org).await? else {
        return Err(AppError::not_found());
    };
    match state.services.ci_value_owner(s, ValueOwner::Org(id)).await {
        Err(ServiceError::Forbidden) => Err(AppError::not_found()),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(Place::Org { name, id }),
    }
}

struct RunnerRow {
    id: String,
    name: String,
    labels: Vec<String>,
    system: String,
    /// The names of a tone and an icon, and the state in words.
    state: (&'static str, &'static str, String),
    seen: Option<Time>,
    version: String,
    is_outdated: bool,
    /// Its jobs run in containers, so it may get code from outside.
    is_apart: bool,
    is_ephemeral: bool,
    accepts_external: bool,
    is_disabled: bool,
}

impl RunnerRow {
    fn new(state: &AppState, listed: Listed) -> Self {
        let is_online = state.services.is_online(&listed.runner);
        let r = listed.runner;
        let shown = match listed.running_jobs {
            _ if r.is_disabled => ("unknown", "circle-dashed", "Gets no jobs".to_owned()),
            _ if !is_online => ("blocking", "circle-x", "Offline".to_owned()),
            0 => ("done", "circle-check", "Ready".to_owned()),
            1 => ("waiting", "activity", "Running 1 job".to_owned()),
            n => ("waiting", "activity", format!("Running {n} jobs")),
        };
        Self {
            id: r.id.to_string(),
            name: r.name,
            labels: r.labels,
            system: format!("{} {}", r.os, r.arch),
            state: shown,
            seen: r.last_seen_at.filter(|_| !is_online).map(Into::into),
            is_outdated: slath_service::updates::is_outdated(&r.version),
            version: r.version,
            is_apart: r.mode != "host",
            is_ephemeral: r.is_ephemeral,
            accepts_external: r.accepts_external,
            is_disabled: r.is_disabled,
        }
    }
}

/// What registers a runner, shown once.
struct NewRunner {
    command: String,
    expires: Time,
}

/// What came of a form.
#[derive(Default)]
struct Outcome {
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    registration: Option<Registration>,
}

struct CiView {
    base: String,
    /// `repository`, `organization`, or `instance`.
    what: &'static str,
    /// The repository belongs to an organization, which may have runners.
    has_org: bool,
    /// The instance runs workflows at all.
    is_enabled: bool,
    runners: Vec<RunnerRow>,
    new_runner: Option<NewRunner>,
    rules: Option<Settings>,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
}

#[derive(Template)]
#[template(path = "repo/settings_ci.html")]
struct RepoCi {
    ctx: PageCtx,
    header: RepoHeader,
    v: CiView,
}

#[derive(Template)]
#[template(path = "org_ci.html")]
struct OrgCi {
    ctx: PageCtx,
    org: String,
    v: CiView,
}

#[derive(Template)]
#[template(path = "admin/ci.html")]
struct InstanceCi {
    ctx: PageCtx,
    section: &'static str,
    v: CiView,
}

async fn view(
    state: &AppState,
    s: &Subject,
    place: &Place,
    outcome: Outcome,
) -> Result<CiView, AppError> {
    let services = &state.services;
    let runners = services.ci_runners(s, place.runners()).await?;
    let runners = runners.into_iter();
    let rules = match place {
        Place::Repo(a) => Some(
            services
                .ci_settings(s, &a.repo.namespace, &a.repo.name)
                .await?,
        ),
        _ => None,
    };
    let new_runner = outcome.registration.map(|new| NewRunner {
        command: format!(
            "slath-runner register {} --token {}",
            state.config.server.public_url.origin(),
            new.token.expose()
        ),
        expires: new.expires_at.into(),
    });
    Ok(CiView {
        base: place.base(),
        what: place.word(),
        has_org: matches!(place, Place::Repo(a) if a.repo.namespace_kind == "org"),
        is_enabled: state.config.ci.enabled,
        runners: runners.map(|r| RunnerRow::new(state, r)).collect(),
        new_runner,
        rules,
        message: outcome.message,
        errors: outcome.errors,
    })
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    outcome: Outcome,
) -> Result<Response, AppError> {
    let has_token = outcome.registration.is_some();
    let v = view(state, s, &place, outcome).await?;
    let is_wrong = !v.errors.is_empty();
    let mut res = match place {
        Place::Repo(a) => {
            let header = RepoHeader::load(state, &a, s, "settings").await;
            render(&RepoCi { ctx, header, v })
        }
        Place::Org { name, .. } => render(&OrgCi { ctx, org: name, v }),
        Place::Instance => {
            let section = "ci";
            render(&InstanceCi { ctx, section, v })
        }
    };
    if is_wrong {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    if has_token {
        let no_store = HeaderValue::from_static("no-store");
        res.headers_mut().insert(header::CACHE_CONTROL, no_store);
    }
    Ok(res)
}

#[derive(Deserialize)]
struct Told {
    status: Option<String>,
}

fn message(status: Option<&str>) -> Option<&'static str> {
    Some(match status? {
        "runner" => "Runner changed.",
        "runner-deleted" => "Runner deleted. It's locked out.",
        "rules" => "Rules saved.",
        _ => return None,
    })
}

async fn show(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
    told: &Told,
) -> Result<Response, AppError> {
    let outcome = Outcome {
        message: message(told.status.as_deref()),
        ..Outcome::default()
    };
    page(state, ctx, s, place, outcome).await
}

fn back(place: &Place, status: &str) -> Response {
    Redirect::to(&format!("{}?status={status}", place.base())).into_response()
}

async fn add_runner(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    place: Place,
) -> Result<Response, AppError> {
    let new = state
        .services
        .create_runner_registration(s, place.runners());
    let outcome = Outcome {
        registration: Some(new.await?),
        ..Outcome::default()
    };
    page(state, ctx, s, place, outcome).await
}

/// One button of a runner's menu.
#[derive(Deserialize)]
struct RunnerForm {
    #[serde(rename = "do", default)]
    what: String,
}

async fn change_runner(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    (place, id): (Place, &str),
    form: &RunnerForm,
) -> Result<Response, AppError> {
    let id = id.parse().map_err(|_| AppError::not_found())?;
    let services = &state.services;
    let mut change = RunnerChange::default();
    match form.what.as_str() {
        "disable" => change.is_disabled = Some(true),
        "enable" => change.is_disabled = Some(false),
        "accept" => change.accepts_external = Some(true),
        "refuse" => change.accepts_external = Some(false),
        "delete" => {
            services.delete_ci_runner(s, place.runners(), id).await?;
            return Ok(back(&place, "runner-deleted"));
        }
        _ => return Err(AppError::bad_request("There's nothing like that to do.")),
    }
    let changed = services.update_ci_runner(s, place.runners(), id, change);
    match changed.await {
        Ok(_) => Ok(back(&place, "runner")),
        Err(ServiceError::Invalid(errors)) => {
            let outcome = Outcome {
                errors,
                ..Outcome::default()
            };
            page(state, ctx, s, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct RulesForm {
    github: Option<String>,
    bots: Option<String>,
    #[serde(default)]
    auto_approve: String,
}

async fn save_rules(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): Path<(String, String)>,
    Form(form): Form<RulesForm>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    let change = Change {
        read_github_workflows: Some(form.github.is_some()),
        trust_bot_runs: Some(form.bots.is_some()),
        auto_approve_external_for: Some(&form.auto_approve),
    };
    let services = &state.services;
    let saved = services.set_ci_settings(&s.subject, (&ns, &repo), change);
    match saved.await {
        Ok(()) => Ok(back(&place, "rules")),
        Err(ServiceError::Invalid(errors)) => {
            let outcome = Outcome {
                errors,
                ..Outcome::default()
            };
            page(&state, ctx, &s.subject, place, outcome).await
        }
        Err(e) => Err(e.into()),
    }
}

type RepoAt = Path<(String, String)>;

async fn repo_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): RepoAt,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = repo_place(&state, &s, (&ns, &repo)).await?;
    show(&state, ctx, &s, place, &told).await
}

async fn repo_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo)): RepoAt,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    add_runner(&state, ctx, &s.subject, place).await
}

async fn repo_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((ns, repo, id)): Path<(String, String, String)>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    let place = repo_place(&state, &s.subject, (&ns, &repo)).await?;
    change_runner(&state, ctx, &s.subject, (place, &id), &form).await
}

async fn org_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path(org): Path<String>,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = org_place(&state, &s, &org).await?;
    show(&state, ctx, &s, place, &told).await
}

async fn org_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(org): Path<String>,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    add_runner(&state, ctx, &s.subject, place).await
}

async fn org_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path((org, id)): Path<(String, String)>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    let place = org_place(&state, &s.subject, &org).await?;
    change_runner(&state, ctx, &s.subject, (place, &id), &form).await
}

async fn instance_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    state.services.require_site_admin(&s)?;
    show(&state, ctx, &s, Place::Instance, &told).await
}

async fn instance_add_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    add_runner(&state, ctx, &s.subject, Place::Instance).await
}

async fn instance_change_runner(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(id): Path<String>,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    state.services.require_site_admin(&s.subject)?;
    change_runner(&state, ctx, &s.subject, (Place::Instance, &id), &form).await
}

pub fn router() -> Router<AppState> {
    let resource = Access::Resource;
    let admin = Access::SiteAdmin;
    Router::new()
        .route_as(
            "/{ns}/{repo}/settings/ci",
            resource,
            get(repo_page).post(save_rules),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/runners",
            resource,
            post(repo_add_runner),
        )
        .route_as(
            "/{ns}/{repo}/settings/ci/runners/{id}",
            resource,
            post(repo_change_runner),
        )
        .route_as("/{org}/-/ci", resource, get(org_page))
        .route_as("/{org}/-/ci/runners", resource, post(org_add_runner))
        .route_as(
            "/{org}/-/ci/runners/{id}",
            resource,
            post(org_change_runner),
        )
        .route_as("/-/admin/ci", admin, get(instance_page))
        .route_as("/-/admin/ci/runners", admin, post(instance_add_runner))
        .route_as(
            "/-/admin/ci/runners/{id}",
            admin,
            post(instance_change_runner),
        )
}
