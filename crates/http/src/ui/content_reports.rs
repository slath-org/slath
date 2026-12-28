// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reporting content to the administrators, and their list of it.

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use slath_core::authz::Subject;
use slath_db::content_reports::{Kind, Reason, Reported, Thing};
use slath_service::ServiceError;
use slath_service::error::FieldError;
use uuid::Uuid;

use super::settings::error_for;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

const PER_PAGE: usize = 25;
/// The administrators' list.
const LIST: &str = "/-/admin/reported";

/// The kind as addresses spell it, and in a sentence.
const KINDS: [(Kind, &str, &str); 6] = [
    (Kind::Issue, "issue", "issue"),
    (Kind::MergeRequest, "merge-request", "merge request"),
    (Kind::Comment, "comment", "comment"),
    (Kind::ReviewComment, "review-comment", "review comment"),
    (Kind::Account, "account", "account"),
    (Kind::Repository, "repository", "repository"),
];

fn noun(kind: Kind) -> &'static str {
    let named = KINDS.iter().find(|k| k.0 == kind);
    named.map_or("content", |k| k.2)
}

/// Where somebody reports something.
pub(super) fn report_path(kind: Kind, id: impl std::fmt::Display) -> String {
    let slug = KINDS.iter().find(|k| k.0 == kind).map_or("", |k| k.1);
    format!("/-/report/{slug}/{id}")
}

const fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Spam => "Spam",
        Reason::Abuse => "Abuse or harassment",
        Reason::Illegal => "Illegal content",
        Reason::Other => "Something else",
    }
}

#[derive(Template)]
#[template(path = "report_content.html")]
struct ReportPage {
    ctx: PageCtx,
    noun: &'static str,
    thing: Thing,
    action: String,
    /// It has been sent.
    is_sent: bool,
    /// The subject reported it before.
    is_change: bool,
    /// Value, name, and whether it's chosen.
    reasons: Vec<(&'static str, &'static str, bool)>,
    note: String,
    errors: Vec<FieldError>,
}

impl ReportPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Default, Deserialize)]
struct ReportQuery {
    #[serde(default)]
    status: String,
}

#[derive(Default, Deserialize)]
struct ReportForm {
    #[serde(default)]
    reason: String,
    #[serde(default)]
    note: String,
}

fn target(kind: &str, id: &str) -> Result<(Kind, Uuid), AppError> {
    let kind = KINDS.iter().find(|k| k.1 == kind);
    match (kind, id.parse()) {
        (Some(kind), Ok(id)) => Ok((kind.0, id)),
        _ => Err(AppError::not_found()),
    }
}

/// The page with the form; `f` is what was entered, if it was refused.
async fn page(
    (state, ctx, subject): (&AppState, PageCtx, &Subject),
    (kind, id): (Kind, Uuid),
    is_sent: bool,
    refused: Option<(ReportForm, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let known = state.services.reportable(subject, kind, id).await?;
    let status = if refused.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let is_change = known.said.is_some();
    let (form, errors) = refused.unwrap_or_else(|| {
        let said = known.said.map(|(reason, note)| ReportForm {
            reason: reason.as_str().to_owned(),
            note,
        });
        (said.unwrap_or_default(), Vec::new())
    });
    let reasons = Reason::ALL.map(|r| (r.as_str(), reason_name(r), r.as_str() == form.reason));
    let mut res = render(&ReportPage {
        ctx,
        noun: noun(kind),
        thing: known.thing,
        action: report_path(kind, id),
        is_sent,
        is_change,
        reasons: reasons.to_vec(),
        note: form.note,
        errors,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn report(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((kind, id)): Path<(String, String)>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, AppError> {
    let of = target(&kind, &id)?;
    page((&state, ctx, &s.subject), of, q.status == "sent", None).await
}

async fn send(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((kind, id)): Path<(String, String)>,
    Form(f): Form<ReportForm>,
) -> Result<Response, AppError> {
    let of = target(&kind, &id)?;
    let services = &state.services;
    let said = (f.reason.as_str(), f.note.as_str());
    match services.report_content(&s.subject, of, said).await {
        Ok(()) => {
            let path = report_path(of.0, of.1);
            Ok(Redirect::to(&format!("{path}?status=sent")).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            page((&state, ctx, &s.subject), of, false, Some((f, errors))).await
        }
        Err(e) => Err(e.into()),
    }
}

/// One thing in the administrators' list.
struct Row {
    id: String,
    noun: &'static str,
    title: String,
    body: String,
    path: String,
    author: Option<String>,
    is_suspended: bool,
    resolved: Option<Time>,
    resolved_by: Option<String>,
    said: Vec<SaidRow>,
    /// Reports that the list doesn't show.
    more: i64,
}

struct SaidRow {
    by: Option<String>,
    reason: &'static str,
    note: String,
    at: Time,
}

impl From<Reported> for Row {
    fn from(r: Reported) -> Self {
        let said: Vec<SaidRow> = r
            .said
            .into_iter()
            .map(|s| SaidRow {
                by: s.by,
                reason: reason_name(s.reason),
                note: s.note,
                at: s.at.into(),
            })
            .collect();
        Self {
            id: r.id.to_string(),
            noun: r.kind.map_or("content", noun),
            title: r.title,
            body: r.body,
            path: r.path,
            author: r.author,
            is_suspended: r.author_is_suspended,
            resolved: r.resolved_at.map(Into::into),
            resolved_by: r.resolved_by,
            more: r.reports - said.len() as i64,
            said,
        }
    }
}

#[derive(Template)]
#[template(path = "admin/reported.html")]
struct ListPage {
    ctx: PageCtx,
    section: &'static str,
    is_resolved: bool,
    message: Option<&'static str>,
    rows: Vec<Row>,
    prev: String,
    next: String,
}

#[derive(Default, Deserialize)]
struct ListQuery {
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: String,
    page: Option<usize>,
}

async fn list(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let is_resolved = q.state == "resolved";
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let window = ((page - 1) * PER_PAGE, PER_PAGE + 1);
    let services = &state.services;
    let mut things = services
        .reported_content(&session.subject(), is_resolved, window)
        .await?;
    let has_more = things.len() > PER_PAGE;
    things.truncate(PER_PAGE);
    let shown = if is_resolved { "resolved" } else { "open" };
    let to = |page: usize, there: bool| {
        if there {
            format!("{LIST}?state={shown}&page={page}")
        } else {
            String::new()
        }
    };
    Ok(render(&ListPage {
        ctx,
        section: "reported",
        is_resolved,
        message: match q.status.as_str() {
            "resolved" => Some("Report resolved."),
            other => super::admin::status_message(Some(other)),
        },
        rows: things.into_iter().map(Into::into).collect(),
        prev: to(page - 1, page > 1),
        next: to(page + 1, has_more),
    }))
}

#[derive(Default, Deserialize)]
struct ResolveForm {
    #[serde(default)]
    note: String,
}

async fn resolve(
    State(state): State<AppState>,
    session: MaybeSession,
    Path(id): Path<String>,
    Form(f): Form<ResolveForm>,
) -> Result<Redirect, AppError> {
    let subject = session.subject();
    state.services.require_site_admin(&subject)?;
    let id = id.parse().map_err(|_| AppError::not_found())?;
    let services = &state.services;
    services
        .resolve_content_report(&subject, id, &f.note)
        .await?;
    Ok(Redirect::to(&format!("{LIST}?status=resolved")))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/-/report/{kind}/{id}",
            Access::Resource,
            get(report).post(send),
        )
        .route_as("/-/admin/reported", Access::SiteAdmin, get(list))
        .route_as(
            "/-/admin/reported/{id}/resolve",
            Access::SiteAdmin,
            post(resolve),
        )
}
