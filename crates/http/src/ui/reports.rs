// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of private reports of security problems. None of them says that
//! a report exists to somebody who doesn't see it.

use askama::Template;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use slath_core::authz::Subject;
use slath_core::ids::ReportId;
use slath_db::reports::{Comment, Event};
use slath_markup::refs::RefContext;
use slath_service::FieldError;
use slath_service::reports::{Reason, Seen};
use slath_service::repos::RepoAccess;
use uuid::Uuid;

use super::repos::RepoHeader;
use super::settings::error_for;
use super::{MarkupHtml, PageCtx, Time, render};
use crate::AppState;
use crate::attachments::{NOT_CACHED, Stored};
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

type OneReport = Path<(String, String, String)>;

fn parsed(id: &str) -> Result<ReportId, AppError> {
    id.parse().map_err(|_| AppError::not_found())
}

fn list_path(a: &RepoAccess) -> String {
    format!("/{}/{}/reports", a.repo.namespace, a.repo.name)
}

fn report_path(a: &RepoAccess, id: ReportId) -> String {
    format!("{}/{id}", list_path(a))
}

/// What became of a report that isn't open.
fn outcome(state: &str, reason: Option<&str>) -> &'static str {
    match (state, reason) {
        ("published", _) => "Published",
        (_, Some("fixed")) => "Fixed",
        (_, Some("not_a_problem")) => "Not a problem",
        (_, Some("duplicate")) => "Duplicate",
        (_, Some("withdrawn")) => "Withdrawn",
        _ => "",
    }
}

fn state_icon(state: &str) -> &'static str {
    match state {
        "open" => "circle-dot",
        "published" => "eye",
        _ => "circle-check",
    }
}

struct CommentView {
    id: String,
    author: Option<String>,
    created: Time,
    edited: bool,
    deleted: bool,
    own: bool,
    html: MarkupHtml,
}

struct EventView {
    icon: &'static str,
    actor: Option<String>,
    text: String,
    user: Option<String>,
    created: Time,
}

enum Item {
    Comment(CommentView),
    Event(EventView),
}

fn event_view(e: Event) -> EventView {
    let word = |key: &str| {
        let value = e.data.get(key).and_then(serde_json::Value::as_str);
        value.unwrap_or_default().to_owned()
    };
    let (icon, text, user) = match e.kind.as_str() {
        "closed" => {
            let how = match word("reason").as_str() {
                "fixed" => "closed this as fixed",
                "duplicate" => "closed this as a duplicate",
                "withdrawn" => "withdrew this",
                _ => "closed this as not a problem",
            };
            ("circle-check", how.to_owned(), None)
        }
        "reopened" => ("circle-dot", "reopened this".to_owned(), None),
        "person_added" => ("users", "added".to_owned(), Some(word("name"))),
        "person_removed" => ("users", "removed".to_owned(), Some(word("name"))),
        _ => {
            let text = format!(
                "changed the title from “{}” to “{}”",
                word("from"),
                word("to")
            );
            ("pencil", text, None)
        }
    };
    EventView {
        icon,
        text,
        user,
        actor: e.actor,
        created: e.created_at.into(),
    }
}

#[derive(Template)]
#[template(path = "repo/report.html")]
struct ReportPage {
    header: RepoHeader,
    ctx: PageCtx,
    list: String,
    base: String,
    title: String,
    state: &'static str,
    state_icon: &'static str,
    state_text: String,
    reporter: Option<String>,
    created: Time,
    edited: bool,
    body_html: MarkupHtml,
    body_empty: bool,
    timeline: Vec<Item>,
    people: Vec<String>,
    can_edit: bool,
    can_comment: bool,
    can_manage: bool,
    /// The reasons for closing it that this person can give.
    closings: Vec<(&'static str, &'static str)>,
    can_reopen: bool,
    /// What somebody has entered that wasn't right.
    comment: String,
    name: String,
    errors: Vec<FieldError>,
}

impl ReportPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Default)]
struct Entered {
    comment: String,
    name: String,
    errors: Vec<FieldError>,
}

fn is_own(s: &Subject, author: Option<slath_core::ids::UserId>) -> bool {
    matches!(s, Subject::User { id, .. } if author == Some(*id))
}

/// How the person can close a report. Only its reporter can withdraw it.
fn closings(s: &Subject, seen: &Seen) -> Vec<(&'static str, &'static str)> {
    let mut found = Vec::new();
    if seen.report.state != "open" {
        return found;
    }
    if seen.can_manage {
        found.extend([
            (Reason::Fixed.as_str(), "Close as fixed"),
            (Reason::NotAProblem.as_str(), "Close as not a problem"),
            (Reason::Duplicate.as_str(), "Close as a duplicate"),
        ]);
    }
    if seen.can_edit && is_own(s, seen.report.reporter_id) {
        found.push((Reason::Withdrawn.as_str(), "Withdraw"));
    }
    found
}

async fn report_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    id: ReportId,
    entered: Entered,
) -> Result<Response, AppError> {
    let services = &state.services;
    let (a, seen) = services.report(s, of, id).await?;
    if seen.report.state == "published" {
        let issue = seen.report.issue.ok_or_else(AppError::not_found)?;
        let path = format!("/{}/{}/issues/{issue}", a.repo.namespace, a.repo.name);
        return Ok(Redirect::to(&path).into_response());
    }
    let whole = services.whole_report(&seen).await?;
    let rc = RefContext {
        ns: a.repo.namespace.clone(),
        repo: a.repo.name.clone(),
    };
    let mut items = Vec::new();
    for Comment {
        id,
        author_id,
        author,
        body,
        edited_at,
        deleted_at,
        created_at,
        ..
    } in whole.comments
    {
        let html = services.render_markdown(s, Some(&rc), &body).await?;
        let view = CommentView {
            id: id.to_string(),
            author,
            created: created_at.into(),
            edited: edited_at.is_some(),
            deleted: deleted_at.is_some(),
            own: is_own(s, author_id),
            html: MarkupHtml::from_markup(html),
        };
        items.push((created_at, Item::Comment(view)));
    }
    let events = whole.events.into_iter();
    items.extend(events.map(|e| (e.created_at, Item::Event(event_view(e)))));
    items.sort_by_key(|(at, _)| *at);

    services.mark_report_read(s, id).await;
    let is_withdrawn = seen.report.state_reason.as_deref() == Some(Reason::Withdrawn.as_str());
    let is_open = seen.report.state == "open";
    let closings = closings(s, &seen);
    let report = seen.report;
    let body_html = services.render_markdown(s, Some(&rc), &report.body).await?;
    let is_wrong = !entered.errors.is_empty();
    let how = outcome(&report.state, report.state_reason.as_deref());
    let page = ReportPage {
        header: RepoHeader::load(state, &a, s, "issues").await,
        ctx,
        list: list_path(&a),
        base: report_path(&a, id),
        title: report.title,
        state: if is_open { "open" } else { "closed" },
        state_icon: state_icon(&report.state),
        state_text: if is_open {
            "Open".to_owned()
        } else {
            how.to_owned()
        },
        reporter: report.reporter,
        created: report.created_at.into(),
        edited: report.edited_at.is_some(),
        body_empty: report.body.trim().is_empty(),
        body_html: MarkupHtml::from_markup(body_html),
        timeline: items.into_iter().map(|(_, item)| item).collect(),
        people: whole.people.into_iter().map(|p| p.name).collect(),
        can_edit: seen.can_edit,
        can_comment: seen.can_comment,
        can_manage: seen.can_manage,
        closings,
        can_reopen: !is_open && (seen.can_manage || (seen.can_edit && is_withdrawn)),
        comment: entered.comment,
        name: entered.name,
        errors: entered.errors,
    };
    let mut res = render(&page);
    if is_wrong {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

/// `GET …/reports/{id}`.
async fn show(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
) -> Result<Response, AppError> {
    let page = (&state, ctx, &s.subject);
    report_page(page, (&ns, &repo), parsed(&id)?, Entered::default()).await
}

fn both(id: &str, other: &str) -> Result<(ReportId, Uuid), AppError> {
    let other = other.parse().map_err(|_| AppError::not_found())?;
    Ok((parsed(id)?, other))
}

/// `GET …/reports/{id}/files/{file}/{name}`.
async fn download(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, id, file, _name)): Path<(String, String, String, String, String)>,
) -> Result<Response, AppError> {
    let which = both(&id, &file)?;
    let s = session.subject();
    let found = state.services.report_file(&s, (&ns, &repo), which);
    let (file, content) = found.await?;
    Ok(Stored::from(&file).send(content, NOT_CACHED))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    let is = Access::Resource;
    Router::new()
        .route_as("/{ns}/{repo}/reports/{id}", is, get(show))
        .route_as(
            "/{ns}/{repo}/reports/{id}/files/{file}/{name}",
            is,
            get(download),
        )
}
