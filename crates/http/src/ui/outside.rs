// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page with the people from outside whose merge requests nobody has to
//! look at first.

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_core::ids::OrgId;
use slath_db::orgs::NamespaceKind;
use slath_service::error::FieldError;
use slath_service::outside::TrustedIn;
use slath_service::repos::RepoAccess;
use slath_service::{ServiceError, outside};

use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// More than that aren't shown; the API has them all.
const MOST: usize = 200;

struct Row {
    name: String,
    by: Option<String>,
    since: Time,
    /// In all repositories of the organization, not only in this one.
    everywhere: bool,
}

#[derive(Template)]
#[template(path = "repo/trusted_contributors.html")]
struct TrustedPage {
    ctx: PageCtx,
    header: RepoHeader,
    rows: Vec<Row>,
    /// The viewer decides for the organization, too.
    can_everywhere: bool,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    form: TrustForm,
}

impl TrustedPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Default, Deserialize)]
struct TrustForm {
    #[serde(default)]
    username: String,
    /// `org` for all of the organization's repositories.
    #[serde(default)]
    within: String,
}

#[derive(Default, Deserialize)]
struct StatusQuery {
    #[serde(default)]
    status: String,
}

fn rows(trusted: Vec<outside::Trusted>, everywhere: bool) -> impl Iterator<Item = Row> {
    trusted.into_iter().map(move |t| Row {
        name: t.name,
        by: t.by,
        since: t.since.into(),
        everywhere,
    })
}

/// The organization of the repository, if the viewer manages it.
async fn managed_org(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
) -> Result<Option<OrgId>, AppError> {
    let services = &state.services;
    match services.resolve_namespace(&a.repo.namespace).await? {
        Some((_, NamespaceKind::Org(id))) => {
            let view = services.org_view(subject, id).await;
            Ok(view.is_ok_and(|org| org.can_manage).then_some(id))
        }
        _ => Ok(None),
    }
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    (ns, repo): (&str, &str),
    status: &str,
    (form, errors): (TrustForm, Vec<FieldError>),
) -> Result<Response, AppError> {
    let services = &state.services;
    let a = services
        .repo_access(subject, ns, repo, Action::MrTriage)
        .await?;
    let here = TrustedIn::Repo {
        namespace: ns,
        name: repo,
    };
    let trusted = services.trusted_contributors(subject, here, (0, MOST));
    let mut all: Vec<Row> = rows(trusted.await?, false).collect();
    let org = managed_org(state, subject, &a).await?;
    if let Some(org) = org {
        let trusted = services.trusted_contributors(subject, TrustedIn::Org(org), (0, MOST));
        all.extend(rows(trusted.await?, true));
    }
    let code = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&TrustedPage {
        ctx,
        header: RepoHeader::load(state, &a, subject, "merge-requests").await,
        rows: all,
        can_everywhere: org.is_some(),
        message: match status {
            "added" => Some("Contributor added."),
            "removed" => Some("Contributor removed."),
            _ => None,
        },
        errors,
        form,
    });
    *res.status_mut() = code;
    Ok(res)
}

async fn show(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, AppError> {
    let form = (TrustForm::default(), Vec::new());
    page(&state, ctx, &s.subject, (&ns, &repo), &q.status, form).await
}

/// Changes one, in the repository or the organization that the form names.
async fn change(
    state: &AppState,
    subject: &Subject,
    (ns, repo): (&str, &str),
    form: &TrustForm,
    is_trusted: bool,
) -> Result<Result<(), Vec<FieldError>>, AppError> {
    let services = &state.services;
    let a = services
        .repo_access(subject, ns, repo, Action::MrTriage)
        .await?;
    let place = if form.within == "org" {
        let org = managed_org(state, subject, &a).await?;
        TrustedIn::Org(org.ok_or(ServiceError::Forbidden)?)
    } else {
        TrustedIn::Repo {
            namespace: ns,
            name: repo,
        }
    };
    let changed = services
        .set_trusted_contributor(subject, place, &form.username, is_trusted)
        .await;
    match changed {
        Ok(()) => Ok(Ok(())),
        Err(ServiceError::Invalid(errors)) => Ok(Err(errors)),
        Err(e) => Err(e.into()),
    }
}

fn back(ns: &str, repo: &str, status: &str) -> Response {
    let to = format!("/{ns}/{repo}/trusted-contributors?status={status}");
    Redirect::to(&to).into_response()
}

async fn add(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<TrustForm>,
) -> Result<Response, AppError> {
    match change(&state, &s.subject, (&ns, &repo), &f, true).await? {
        Ok(()) => Ok(back(&ns, &repo, "added")),
        Err(errors) => page(&state, ctx, &s.subject, (&ns, &repo), "", (f, errors)).await,
    }
}

async fn remove(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<TrustForm>,
) -> Result<Response, AppError> {
    match change(&state, &s.subject, (&ns, &repo), &f, false).await? {
        Ok(()) => Ok(back(&ns, &repo, "removed")),
        Err(errors) => page(&state, ctx, &s.subject, (&ns, &repo), "", (f, errors)).await,
    }
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/{ns}/{repo}/trusted-contributors",
            Access::Resource,
            get(show).post(add),
        )
        .route_as(
            "/{ns}/{repo}/trusted-contributors/remove",
            Access::Resource,
            post(remove),
        )
}
