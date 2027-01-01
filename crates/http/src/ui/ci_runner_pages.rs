// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setting up a runner, and the page of one. The same handlers serve a
//! repository, an organization, and the instance.

use std::collections::HashMap;

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{MethodRouter, get, post};
use serde::Deserialize;
use slath_core::authz::Subject;
use slath_service::runner_tests::Setup;
use slath_service::runners::{Registration, RunnerChange};
use slath_service::{FieldError, ServiceError};
use uuid::Uuid;

use super::ci_runners::{NewRunner, RunnerPage, SetupSteps, TestView};
use super::ci_settings::{Outcome, Place, Told, back, message, org_place, page, repo_place};
use super::repos::RepoHeader;
use super::{HxRequest, PageCtx, render, render_hx};
use crate::AppState;
use crate::auth::{MaybeSession, Sudo};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// What the path names: `ns` and `repo`, `org`, or neither, and `id`.
type Named = Path<HashMap<String, String>>;

async fn place(
    state: &AppState,
    s: &Subject,
    named: &HashMap<String, String>,
) -> Result<Place, AppError> {
    let part = |name| named.get(name).map(String::as_str);
    match (part("ns"), part("repo"), part("org")) {
        (Some(ns), Some(repo), _) => repo_place(state, s, (ns, repo)).await,
        (_, _, Some(org)) => org_place(state, s, org).await,
        _ => {
            state.services.require_site_admin(s)?;
            Ok(Place::Instance)
        }
    }
}

fn id<T: std::str::FromStr>(named: &HashMap<String, String>) -> Result<T, AppError> {
    let id = named.get("id").and_then(|id| id.parse().ok());
    id.ok_or_else(AppError::not_found)
}

/// How the jobs of a new runner are to run.
#[derive(Deserialize)]
struct NewForm {
    #[serde(default)]
    mode: String,
    external: Option<String>,
}

fn command(state: &AppState, new: &Registration, mode: &str) -> String {
    let server = state.config.server.public_url.origin();
    let host = if mode == "host" { " --host" } else { "" };
    format!(
        "slath-runner register {server} --token {}{host} &&\n  slath-runner doctor &&\n  slath-runner run",
        new.token.expose()
    )
}

async fn add(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(named): Named,
    Form(form): Form<NewForm>,
) -> Result<Response, AppError> {
    let place = place(&state, &s.subject, &named).await?;
    // The box is hidden for the other mode, but may be checked.
    let accepts_external = form.external.is_some() && form.mode != "host";
    let services = &state.services;
    let new = services.create_runner_registration(&s.subject, place.runners(), accepts_external);
    let new = new.await?;
    let new_runner = NewRunner {
        command: Some(command(&state, &new, &form.mode)),
        expires: Some(new.expires_at.into()),
        steps: SetupSteps::new(&place.base(), new.id, None),
    };
    page(&state, ctx, &s.subject, place, Outcome::of(new_runner)).await
}

/// The part of the page that says how far the setup is.
#[derive(Template)]
#[template(path = "ci/setup_steps.html")]
struct StepsPart<'a> {
    ctx: &'a PageCtx,
    steps: &'a SetupSteps,
}

/// How far the setup is. As a whole page, for browsers without scripts, it
/// leads to the runner as soon as there is one.
async fn setup(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path(named): Named,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = place(&state, &s, &named).await?;
    // What isn't an ID is as unknown as any other.
    let id = id(&named).unwrap_or_else(|_| Uuid::nil());
    let found = state.services.runner_setup(&s, place.runners(), id).await?;
    if hx.partial {
        let steps = SetupSteps::new(&place.base(), id, Some(&found));
        let part = StepsPart {
            ctx: &ctx,
            steps: &steps,
        };
        return Ok(render_hx(hx, &part, &part));
    }
    let new_runner = match &found {
        Setup::Registered(runner) => {
            let page = format!("{}/runners/{}", place.base(), runner.runner.id);
            return Ok(Redirect::to(&page).into_response());
        }
        Setup::Waiting(until) => NewRunner {
            command: None,
            expires: Some((*until).into()),
            steps: SetupSteps::new(&place.base(), id, Some(&found)),
        },
        Setup::Gone => NewRunner {
            command: None,
            expires: None,
            steps: SetupSteps::new(&place.base(), id, Some(&found)),
        },
    };
    page(&state, ctx, &s, place, Outcome::of(new_runner)).await
}

/// What the page of one runner shows, whoever's it is.
struct RunnerView {
    /// Of the page before it, and its name.
    base: String,
    up: &'static str,
    page: RunnerPage,
    test: TestView,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
}

#[derive(Template)]
#[template(path = "repo/settings_ci_runner.html")]
struct RepoRunner {
    ctx: PageCtx,
    header: RepoHeader,
    v: RunnerView,
}

#[derive(Template)]
#[template(path = "org_ci_runner.html")]
struct OrgRunner {
    ctx: PageCtx,
    org: String,
    v: RunnerView,
}

#[derive(Template)]
#[template(path = "admin/ci_runner.html")]
struct InstanceRunner {
    ctx: PageCtx,
    section: &'static str,
    v: RunnerView,
}

/// The part of the page that changes while a test job runs.
#[derive(Template)]
#[template(path = "ci/runner_test.html")]
struct TestPart<'a> {
    ctx: &'a PageCtx,
    test: &'a TestView,
}

async fn show(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path(named): Named,
    Query(told): Query<Told>,
) -> Result<Response, AppError> {
    let s = session.subject();
    let place = place(&state, &s, &named).await?;
    if hx.partial {
        let id = id(&named)?;
        let test = state.services.runner_test(&s, place.runners(), id).await?;
        let test = TestView::new(&place.base(), id, test.as_ref());
        let part = TestPart {
            ctx: &ctx,
            test: &test,
        };
        return Ok(render_hx(hx, &part, &part));
    }
    let told = (message(told.status.as_deref()), Vec::new());
    runner_page(&state, ctx, &s, (place, &named), told).await
}

async fn runner_page(
    state: &AppState,
    ctx: PageCtx,
    s: &Subject,
    (place, named): (Place, &HashMap<String, String>),
    (message, errors): (Option<&'static str>, Vec<FieldError>),
) -> Result<Response, AppError> {
    let id = id(named)?;
    let services = &state.services;
    let (runner, jobs) = services.ci_runner(s, place.runners(), id).await?;
    let test = services.runner_test(s, place.runners(), id).await?;
    let is_wrong = !errors.is_empty();
    let v = RunnerView {
        base: place.base(),
        up: match place {
            Place::Org { .. } => "CI settings",
            _ => "CI",
        },
        page: RunnerPage::new(state, runner, &jobs),
        test: TestView::new(&place.base(), id, test.as_ref()),
        message,
        errors,
    };
    let mut res = match place {
        Place::Repo(a) => {
            let header = RepoHeader::load(state, &a, s, "settings").await;
            render(&RepoRunner { ctx, header, v })
        }
        Place::Org { name, .. } => render(&OrgRunner { ctx, org: name, v }),
        Place::Instance => {
            let section = "ci";
            render(&InstanceRunner { ctx, section, v })
        }
    };
    if is_wrong {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

/// One button on a runner's page.
#[derive(Deserialize)]
struct RunnerForm {
    #[serde(rename = "do", default)]
    what: String,
}

async fn change(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(s): Sudo,
    Path(named): Named,
    Form(form): Form<RunnerForm>,
) -> Result<Response, AppError> {
    let (s, services) = (&s.subject, &state.services);
    let place = place(&state, s, &named).await?;
    let id = id(&named)?;
    let own = format!("{}/runners/{id}", place.base());
    let change = |accepts_external, is_disabled| RunnerChange {
        accepts_external,
        is_disabled,
    };
    let change = match form.what.as_str() {
        "accept" => change(Some(true), None),
        "refuse" => change(Some(false), None),
        "disable" => change(None, Some(true)),
        "enable" => change(None, Some(false)),
        "delete" => {
            services.delete_ci_runner(s, place.runners(), id).await?;
            return Ok(back(&place, "runner-deleted"));
        }
        "test" => {
            return match services.test_runner(s, place.runners(), id).await {
                Ok(()) => Ok(Redirect::to(&format!("{own}#test-heading")).into_response()),
                Err(ServiceError::Invalid(errors)) => {
                    runner_page(&state, ctx, s, (place, &named), (None, errors)).await
                }
                Err(e) => Err(e.into()),
            };
        }
        _ => return Err(AppError::bad_request("There’s nothing like that to do.")),
    };
    match services
        .update_ci_runner(s, place.runners(), id, change)
        .await
    {
        Ok(_) => Ok(Redirect::to(&format!("{own}?status=runner")).into_response()),
        Err(ServiceError::Invalid(errors)) => {
            runner_page(&state, ctx, s, (place, &named), (None, errors)).await
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    let (resource, admin) = (Access::Resource, Access::SiteAdmin);
    let one = || -> MethodRouter<AppState> { get(show).post(change) };
    Router::new()
        .route_as("/{ns}/{repo}/settings/ci/runners", resource, post(add))
        .route_as("/{ns}/{repo}/settings/ci/runners/{id}", resource, one())
        .route_as(
            "/{ns}/{repo}/settings/ci/runners/setup/{id}",
            resource,
            get(setup),
        )
        .route_as("/{org}/-/ci/runners", resource, post(add))
        .route_as("/{org}/-/ci/runners/{id}", resource, one())
        .route_as("/{org}/-/ci/runners/setup/{id}", resource, get(setup))
        .route_as("/-/admin/ci/runners", admin, post(add))
        .route_as("/-/admin/ci/runners/{id}", admin, one())
        .route_as("/-/admin/ci/runners/setup/{id}", admin, get(setup))
}
