// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages with the accounts that a person or an organization has blocked.

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::Subject;
use slath_service::ServiceError;
use slath_service::blocks::BlockedFrom;
use slath_service::error::FieldError;

use super::issues::enc;
use super::profiles::org_of;
use super::settings::error_for;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

const PER_PAGE: usize = 50;

struct Row {
    name: String,
    is_bot: bool,
    note: String,
    /// Who blocked it, where several people can.
    by: Option<String>,
    since: Time,
}

#[derive(Template)]
#[template(path = "blocks.html")]
struct BlocksPage {
    ctx: PageCtx,
    tab: &'static str,
    /// `None` for one's own.
    org: Option<String>,
    base: String,
    rows: Vec<Row>,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    username: String,
    note: String,
    prev: String,
    next: String,
}

impl BlocksPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Default, Deserialize)]
struct BlocksQuery {
    #[serde(default)]
    status: String,
    /// Whom the form begins with.
    #[serde(default)]
    name: String,
    page: Option<usize>,
}

#[derive(Default, Deserialize)]
struct BlockForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    note: String,
}

/// Whose blocks a request is about, and where their page is.
struct Place {
    from: BlockedFrom,
    org: Option<String>,
    base: String,
}

impl Place {
    fn mine() -> Self {
        Self {
            from: BlockedFrom::Mine,
            org: None,
            base: "/-/settings/blocked".to_owned(),
        }
    }

    async fn of_org(state: &AppState, org: &str) -> Result<Self, AppError> {
        let (name, id) = org_of(state, org).await?;
        Ok(Self {
            from: BlockedFrom::Org(id),
            base: format!("/{name}/-/blocked"),
            org: Some(name),
        })
    }

    async fn page(
        self,
        (state, ctx, subject): (&AppState, PageCtx, &Subject),
        q: BlocksQuery,
        (form, errors): (BlockForm, Vec<FieldError>),
    ) -> Result<Response, AppError> {
        let page = q.page.unwrap_or(1).clamp(1, 10_000);
        let window = ((page - 1) * PER_PAGE, PER_PAGE + 1);
        let mut blocks = state.services.blocks(subject, self.from, window).await?;
        let has_more = blocks.len() > PER_PAGE;
        blocks.truncate(PER_PAGE);
        let row = |block: slath_db::blocks::Block| Row {
            name: block.name,
            is_bot: block.is_bot,
            note: block.note,
            by: block.by.filter(|_| self.org.is_some()),
            since: block.since.into(),
        };
        let to = |page: usize| format!("{}?page={page}", self.base);
        let status = if errors.is_empty() {
            StatusCode::OK
        } else {
            StatusCode::UNPROCESSABLE_ENTITY
        };
        let mut res = render(&BlocksPage {
            ctx,
            tab: "blocked",
            rows: blocks.into_iter().map(row).collect(),
            message: match q.status.as_str() {
                "blocked" => Some("Account blocked."),
                "unblocked" => Some("Account unblocked."),
                _ => None,
            },
            errors,
            username: form.username,
            note: form.note,
            prev: if page > 1 {
                to(page - 1)
            } else {
                String::new()
            },
            next: if has_more {
                to(page + 1)
            } else {
                String::new()
            },
            org: self.org,
            base: self.base,
        });
        *res.status_mut() = status;
        Ok(res)
    }

    async fn show(
        self,
        state: &AppState,
        ctx: PageCtx,
        subject: &Subject,
        q: BlocksQuery,
    ) -> Result<Response, AppError> {
        let form = BlockForm {
            username: q.name.clone(),
            note: String::new(),
        };
        self.page((state, ctx, subject), q, (form, Vec::new()))
            .await
    }

    async fn add(
        self,
        state: &AppState,
        ctx: PageCtx,
        subject: &Subject,
        f: BlockForm,
    ) -> Result<Response, AppError> {
        let services = &state.services;
        match services
            .block(subject, self.from, &f.username, &f.note)
            .await
        {
            Ok(()) => Ok(Redirect::to(&format!("{}?status=blocked", self.base)).into_response()),
            Err(ServiceError::Invalid(errors)) => {
                let q = BlocksQuery::default();
                self.page((state, ctx, subject), q, (f, errors)).await
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn remove(
        self,
        state: &AppState,
        subject: &Subject,
        f: BlockForm,
    ) -> Result<Response, AppError> {
        let services = &state.services;
        services.unblock(subject, self.from, &f.username).await?;
        Ok(Redirect::to(&format!("{}?status=unblocked", self.base)).into_response())
    }
}

/// Where somebody is blocked from the page of their account.
pub(super) fn block_path(name: &str) -> String {
    format!("/-/settings/blocked?name={}", enc(name))
}

async fn mine(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Query(q): Query<BlocksQuery>,
) -> Result<Response, AppError> {
    Place::mine().show(&state, ctx, &s.subject, q).await
}

async fn add_mine(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Form(f): Form<BlockForm>,
) -> Result<Response, AppError> {
    Place::mine().add(&state, ctx, &s.subject, f).await
}

async fn remove_mine(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Form(f): Form<BlockForm>,
) -> Result<Response, AppError> {
    Place::mine().remove(&state, &s.subject, f).await
}

async fn of_org(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path(org): Path<String>,
    Query(q): Query<BlocksQuery>,
) -> Result<Response, AppError> {
    let place = Place::of_org(&state, &org).await?;
    place.show(&state, ctx, &s.subject, q).await
}

async fn add_of_org(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path(org): Path<String>,
    Form(f): Form<BlockForm>,
) -> Result<Response, AppError> {
    let place = Place::of_org(&state, &org).await?;
    place.add(&state, ctx, &s.subject, f).await
}

async fn remove_of_org(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path(org): Path<String>,
    Form(f): Form<BlockForm>,
) -> Result<Response, AppError> {
    let place = Place::of_org(&state, &org).await?;
    place.remove(&state, &s.subject, f).await
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/-/settings/blocked",
            Access::Account,
            get(mine).post(add_mine),
        )
        .route_as(
            "/-/settings/blocked/remove",
            Access::Account,
            post(remove_mine),
        )
        .route_as(
            "/{org}/-/blocked",
            Access::Resource,
            get(of_org).post(add_of_org),
        )
        .route_as(
            "/{org}/-/blocked/remove",
            Access::Resource,
            post(remove_of_org),
        )
}
