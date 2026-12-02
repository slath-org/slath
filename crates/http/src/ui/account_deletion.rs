// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deleting one's own account: a page that lists what blocks it and what
//! it changes, and the confirmation, both in sudo mode.

use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_service::account_deletion::DeletionPlan;

use super::{PageCtx, render};
use crate::AppState;
use crate::auth::Sudo;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Template)]
#[template(path = "settings/delete_account.html")]
struct DeletePage<'a> {
    ctx: PageCtx,
    tab: &'static str,
    name: String,
    blocked: bool,
    plan: DeletionPlan,
    error: Option<&'a str>,
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    session: &slath_service::sessions::Session,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let name = ctx
        .user
        .as_ref()
        .map(|u| u.name.clone())
        .unwrap_or_default();
    let plan = state
        .services
        .deletion_plan(&session.subject, &name)
        .await?;
    let failed = error.is_some();
    let mut res = render(&DeletePage {
        ctx,
        tab: "profile",
        name,
        blocked: plan.blocked(),
        plan,
        error,
    });
    if failed {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

async fn show(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(session): Sudo,
) -> Result<Response, AppError> {
    page(&state, ctx, &session, None).await
}

#[derive(Deserialize)]
struct Confirm {
    #[serde(default)]
    confirm: String,
}

async fn delete(
    State(state): State<AppState>,
    ctx: PageCtx,
    Sudo(session): Sudo,
    Form(f): Form<Confirm>,
) -> Result<Response, AppError> {
    let name = ctx
        .user
        .as_ref()
        .map(|u| u.name.clone())
        .unwrap_or_default();
    if f.confirm.trim() != name {
        return page(
            &state,
            ctx,
            &session,
            Some("Type your username to confirm."),
        )
        .await;
    }
    state
        .services
        .delete_account(&session.subject, &name)
        .await?;
    Ok(Redirect::to("/").into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new().route_as(
        "/-/settings/delete",
        Access::Account,
        get(show).post(delete),
    )
}
