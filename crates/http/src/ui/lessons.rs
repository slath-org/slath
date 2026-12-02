// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Proposing an instruction change from a review thread: choose an agent
//! instruction file of the target branch, edit it, and open a merge
//! request with the edit.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_service::lessons::{LessonForm, NewLesson};
use slath_service::{FieldError, ServiceError};

use super::merge_requests::{TAB, mr_url, number};
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{MarkupHtml, PageCtx, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Template)]
#[template(path = "repo/lesson.html")]
struct LessonPage {
    ctx: PageCtx,
    header: RepoHeader,
    form: LessonForm,
    /// The thread's first comment, rendered.
    quote: MarkupHtml,
    action: String,
    /// The thread on its merge request.
    back: String,
    choose_href: String,
    text: String,
    title: String,
    new_path: String,
    errors: Vec<FieldError>,
}

impl LessonPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Deserialize, Default)]
struct ChooseQuery {
    #[serde(default)]
    path: Option<String>,
    /// The chooser's "A new file".
    #[serde(default)]
    new_path: String,
    #[serde(default)]
    choose: Option<String>,
}

#[derive(Deserialize)]
struct LessonSubmit {
    #[serde(default)]
    path: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    base_blob: String,
}

fn thread_id(s: &str) -> Result<uuid::Uuid, AppError> {
    s.parse().map_err(|_| AppError::not_found())
}

async fn page(
    state: &AppState,
    ctx: PageCtx,
    s: &slath_core::authz::Subject,
    (ns, repo, n): (&str, &str, i32),
    form: LessonForm,
    (text, title, new_path): (Option<String>, Option<String>, String),
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let (a, _) = state.services.mr(s, ns, repo, n).await?;
    // The thread's first comment as the conversation shows it.
    let rc = slath_markup::refs::RefContext {
        ns: a.repo.namespace.clone(),
        repo: a.repo.name.clone(),
    };
    let quote = MarkupHtml::from_markup(
        state
            .services
            .render_markdown(s, Some(&rc), &form.quote)
            .await?,
    );
    let base = mr_url(ns, repo, n, &format!("/threads/{}/lesson", form.thread));
    let unprocessable = !errors.is_empty();
    let mut res = render(&LessonPage {
        header: RepoHeader::load(state, &a, s, TAB).await,
        back: mr_url(ns, repo, n, &format!("#thread-{}", form.thread)),
        choose_href: format!("{base}?choose=1"),
        action: base,
        text: text.unwrap_or_else(|| {
            form.file
                .as_ref()
                .map(|f| f.text.clone())
                .unwrap_or_default()
        }),
        title: title.unwrap_or_else(|| form.title.clone()),
        new_path,
        quote,
        form,
        errors,
        ctx,
    });
    if unprocessable {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

async fn lesson_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, id)): Path<(String, String, String, String)>,
    Query(q): Query<ChooseQuery>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let thread = thread_id(&id)?;
    let choose = q.choose.is_some();
    // The chooser sends `path` empty for "A new file".
    let path = match q.path.as_deref().map(str::trim) {
        Some("") => Some(q.new_path.trim()).filter(|p| !p.is_empty()),
        p => p,
    };
    let services = &state.services;
    let found = services
        .lesson_form(&s.subject, (&ns, &repo, n), thread, path, choose)
        .await;
    let (form, errors) = match found {
        Ok(f) => (f, Vec::new()),
        Err(ServiceError::Invalid(errors)) => (
            services
                .lesson_form(&s.subject, (&ns, &repo, n), thread, None, true)
                .await?,
            errors,
        ),
        Err(e) => return Err(e.into()),
    };
    page(
        &state,
        ctx,
        &s.subject,
        (&ns, &repo, n),
        form,
        (None, None, q.new_path),
        errors,
    )
    .await
}

async fn propose(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, id)): Path<(String, String, String, String)>,
    Form(f): Form<LessonSubmit>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let thread = thread_id(&id)?;
    let lesson = NewLesson {
        path: f.path.clone(),
        text: f.text.clone(),
        title: f.title.clone(),
        base_blob: Some(f.base_blob.clone()),
    };
    match state
        .services
        .propose_instruction_change(&s.subject, (&ns, &repo, n), thread, &lesson)
        .await
    {
        Ok(m) => Ok(Redirect::to(&mr_url(&ns, &repo, m.number, "")).into_response()),
        Err(ServiceError::Invalid(errors)) => {
            let path = Some(f.path.as_str()).filter(|p| !p.trim().is_empty());
            let form = match state
                .services
                .lesson_form(&s.subject, (&ns, &repo, n), thread, path, false)
                .await
            {
                Ok(form) => form,
                Err(ServiceError::Invalid(_)) => {
                    state
                        .services
                        .lesson_form(&s.subject, (&ns, &repo, n), thread, None, true)
                        .await?
                }
                Err(e) => return Err(e.into()),
            };
            page(
                &state,
                ctx,
                &s.subject,
                (&ns, &repo, n),
                form,
                (Some(f.text), Some(f.title), String::new()),
                errors,
            )
            .await
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new().route_as(
        "/{ns}/{repo}/merge-requests/{n}/threads/{id}/lesson",
        Access::Resource,
        get(lesson_page).post(propose),
    )
}
