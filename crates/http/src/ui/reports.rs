// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of private reports of security problems. None of them says that
//! a report exists to somebody who doesn't see it.

use askama::Template;
use axum::extract::{DefaultBodyLimit, Form, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Json, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject, Visibility};
use slath_core::ids::ReportId;
use slath_db::reports::{Comment, Event, Report};
use slath_markup::refs::RefContext;
use slath_service::reports::{Reason, Seen, report_file_path};
use slath_service::repos::RepoAccess;
use slath_service::{ConflictCode, FieldError, ServiceError};
use uuid::Uuid;

use super::repos::RepoHeader;
use super::settings::error_for;
use super::{MarkupHtml, PageCtx, Time, render};
use crate::AppState;
use crate::attachments::{NOT_CACHED, Stored, receive_file};
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Reports on one page of the list.
const PAGE: i64 = 30;

type OneRepo = Path<(String, String)>;
type OneReport = Path<(String, String, String)>;
type OneOfReport = Path<(String, String, String, String)>;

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

struct Row {
    href: String,
    title: String,
    icon: &'static str,
    outcome: &'static str,
    reporter: Option<String>,
    updated: Time,
    comments: i64,
}

fn row(a: &RepoAccess, report: Report) -> Row {
    let title = match report.issue {
        Some(number) => format!("Issue #{number}"),
        None if report.state == "published" => "An issue that’s gone".to_owned(),
        None => report.title,
    };
    Row {
        href: report_path(a, report.id),
        title,
        icon: state_icon(&report.state),
        outcome: outcome(&report.state, report.state_reason.as_deref()),
        reporter: report.reporter,
        updated: report.updated_at.into(),
        comments: report.comments,
    }
}

#[derive(Template)]
#[template(path = "repo/reports.html")]
struct ListPage {
    header: RepoHeader,
    ctx: PageCtx,
    state: &'static str,
    open: i64,
    closed: i64,
    reports: Vec<Row>,
    sees_all: bool,
    can_report: bool,
    next: Option<String>,
}

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    state: String,
    page: Option<i64>,
}

/// `GET /{ns}/{repo}/reports`.
async fn list(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): OneRepo,
    Query(q): Query<ListQuery>,
) -> Result<Response, AppError> {
    let is_open = q.state != "closed";
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let services = &state.services;
    let part = ((page - 1) * PAGE, PAGE + 1);
    let found = services.reports(&s.subject, (&ns, &repo), is_open, part);
    let (a, reports, (open, closed)) = found.await?;
    let can_report = services.can_report(&s.subject, (&ns, &repo)).await.is_ok();
    // Nothing here tells whether others have reported something.
    if open + closed == 0 && !can_report {
        return Err(AppError::not_found());
    }
    let state_name = if is_open { "open" } else { "closed" };
    let has_more = reports.len() > usize::try_from(PAGE).unwrap_or(usize::MAX);
    let shown = usize::try_from(PAGE).unwrap_or(usize::MAX);
    Ok(render(&ListPage {
        header: RepoHeader::load(&state, &a, &s.subject, "reports").await,
        state: state_name,
        open,
        closed,
        reports: reports
            .into_iter()
            .take(shown)
            .map(|r| row(&a, r))
            .collect(),
        sees_all: a.can(&s.subject, Action::ReportManage),
        can_report,
        next: has_more.then(|| format!("?state={state_name}&page={}", page + 1)),
        ctx,
    }))
}

#[derive(Template)]
#[template(path = "repo/report_form.html")]
struct FormPage {
    header: RepoHeader,
    ctx: PageCtx,
    heading: &'static str,
    levels: Vec<(String, &'static str)>,
    is_new: bool,
    /// `None`: it's a comment, which has none.
    title: Option<String>,
    body: String,
    action: String,
    back: String,
    /// Where files go; empty as long as there's no report.
    upload: String,
    errors: Vec<FieldError>,
}

impl FormPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }

    fn respond(self) -> Response {
        let is_wrong = !self.errors.is_empty();
        let mut res = render(&self);
        if is_wrong {
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        }
        res
    }
}

#[derive(Deserialize, Default)]
struct TextForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

async fn new_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    form: TextForm,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let a = state.services.can_report(s, of).await?;
    let from = match a.repo.issues_enabled {
        true => (
            format!("/{}/{}/issues", a.repo.namespace, a.repo.name),
            "Issues",
        ),
        false => (list_path(&a), "Private reports"),
    };
    let page = FormPage {
        header: RepoHeader::load(state, &a, s, "reports").await,
        ctx,
        heading: "Report a security problem",
        back: from.0.clone(),
        levels: vec![from],
        is_new: true,
        title: Some(form.title),
        body: form.body,
        action: list_path(&a),
        upload: String::new(),
        errors,
    };
    Ok(page.respond())
}

/// `GET …/reports/new`.
async fn new_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): OneRepo,
) -> Result<Response, AppError> {
    let page = (&state, ctx, &s.subject);
    new_page(page, (&ns, &repo), TextForm::default(), Vec::new()).await
}

/// `POST …/reports`.
async fn create(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): OneRepo,
    Form(form): Form<TextForm>,
) -> Result<Response, AppError> {
    let of = (ns.as_str(), repo.as_str());
    let text = (form.title.as_str(), form.body.as_str());
    match state.services.create_report(&s.subject, of, text).await {
        Ok(made) => Ok(Redirect::to(&format!("/{ns}/{repo}/reports/{}", made.id)).into_response()),
        Err(ServiceError::Invalid(errors)) => {
            new_page((&state, ctx, &s.subject), of, form, errors).await
        }
        Err(e) => Err(e.into()),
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
        header: RepoHeader::load(state, &a, s, "reports").await,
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

async fn edit_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    id: ReportId,
    entered: Option<(TextForm, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let (a, seen) = state.services.report(s, of, id).await?;
    if !seen.can_edit {
        return Err(AppError::forbidden());
    }
    let (texts, errors) = entered.unwrap_or_else(|| {
        let texts = TextForm {
            title: seen.report.title,
            body: seen.report.body,
        };
        (texts, Vec::new())
    });
    let base = report_path(&a, id);
    let page = FormPage {
        header: RepoHeader::load(state, &a, s, "reports").await,
        ctx,
        heading: "Edit report",
        levels: vec![(list_path(&a), "Private reports"), (base.clone(), "Report")],
        is_new: false,
        title: Some(texts.title),
        body: texts.body,
        action: format!("{base}/edit"),
        upload: format!("{base}/files"),
        back: base,
        errors,
    };
    Ok(page.respond())
}

/// `GET …/reports/{id}/edit`.
async fn edit_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
) -> Result<Response, AppError> {
    edit_page((&state, ctx, &s.subject), (&ns, &repo), parsed(&id)?, None).await
}

fn to_report(ns: &str, repo: &str, id: ReportId) -> Response {
    Redirect::to(&format!("/{ns}/{repo}/reports/{id}")).into_response()
}

/// `POST …/reports/{id}/edit`.
async fn save(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    Form(form): Form<TextForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    let text = (Some(form.title.as_str()), Some(form.body.as_str()));
    match state.services.edit_report(&s.subject, of, id, text).await {
        Ok(()) => Ok(to_report(&ns, &repo, id)),
        Err(ServiceError::Invalid(errors)) => {
            let entered = Some((form, errors));
            edit_page((&state, ctx, &s.subject), of, id, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/reports/{id}/comments`.
async fn comment(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    Form(form): Form<TextForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    let services = &state.services;
    match services
        .comment_on_report(&s.subject, of, id, &form.body)
        .await
    {
        Ok(comment) => {
            let path = format!("/{ns}/{repo}/reports/{id}#comment-{comment}");
            Ok(Redirect::to(&path).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            let entered = Entered {
                comment: form.body,
                errors,
                ..Entered::default()
            };
            report_page((&state, ctx, &s.subject), of, id, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn comment_page(
    (state, ctx, s): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    (id, comment): (ReportId, Uuid),
    entered: Option<(String, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let (a, seen) = state.services.report(s, of, id).await?;
    let whole = state.services.whole_report(&seen).await?;
    let found = whole.comments.into_iter().find(|c| c.id == comment);
    let found = found.filter(|c| c.deleted_at.is_none());
    let found = found.ok_or_else(AppError::not_found)?;
    if !seen.can_comment || !is_own(s, found.author_id) {
        return Err(AppError::forbidden());
    }
    let (body, errors) = entered.unwrap_or((found.body, Vec::new()));
    let base = report_path(&a, id);
    let page = FormPage {
        header: RepoHeader::load(state, &a, s, "reports").await,
        ctx,
        heading: "Edit comment",
        levels: vec![(list_path(&a), "Private reports"), (base.clone(), "Report")],
        is_new: false,
        title: None,
        body,
        action: format!("{base}/comments/{comment}/edit"),
        upload: format!("{base}/files"),
        back: format!("{base}#comment-{comment}"),
        errors,
    };
    Ok(page.respond())
}

fn both(id: &str, other: &str) -> Result<(ReportId, Uuid), AppError> {
    let other = other.parse().map_err(|_| AppError::not_found())?;
    Ok((parsed(id)?, other))
}

/// `GET …/reports/{id}/comments/{comment}/edit`.
async fn comment_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id, comment)): OneOfReport,
) -> Result<Response, AppError> {
    let page = (&state, ctx, &s.subject);
    comment_page(page, (&ns, &repo), both(&id, &comment)?, None).await
}

/// `POST …/reports/{id}/comments/{comment}/edit`.
async fn save_comment(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id, comment)): OneOfReport,
    Form(form): Form<TextForm>,
) -> Result<Response, AppError> {
    let (of, which) = ((ns.as_str(), repo.as_str()), both(&id, &comment)?);
    let services = &state.services;
    let changed = services.change_report_comment(&s.subject, of, which, Some(&form.body));
    match changed.await {
        Ok(()) => Ok(to_report(&ns, &repo, which.0)),
        Err(ServiceError::Invalid(errors)) => {
            let entered = Some((form.body, errors));
            comment_page((&state, ctx, &s.subject), of, which, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/reports/{id}/comments/{comment}/delete`.
async fn delete_comment(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id, comment)): OneOfReport,
) -> Result<Response, AppError> {
    let which = both(&id, &comment)?;
    let services = &state.services;
    let deleted = services.change_report_comment(&s.subject, (&ns, &repo), which, None);
    deleted.await?;
    Ok(to_report(&ns, &repo, which.0))
}

#[derive(Deserialize)]
struct StateForm {
    /// Empty: open it again.
    #[serde(default)]
    reason: String,
}

/// `POST …/reports/{id}/state`.
async fn set_state(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    Form(form): Form<StateForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    state.services.report(&s.subject, of, id).await?;
    let reason = match form.reason.as_str() {
        "" => None,
        reason => {
            let known = Reason::parse(reason);
            Some(known.ok_or_else(|| AppError::bad_request("There’s no such reason."))?)
        }
    };
    let services = &state.services;
    services.close_report(&s.subject, of, id, reason).await?;
    Ok(to_report(&ns, &repo, id))
}

#[derive(Deserialize)]
struct PersonForm {
    #[serde(default)]
    name: String,
}

/// `POST …/reports/{id}/people`.
async fn add_person(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    Form(form): Form<PersonForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    let services = &state.services;
    match services.add_to_report(&s.subject, of, id, &form.name).await {
        Ok(()) => Ok(to_report(&ns, &repo, id)),
        Err(ServiceError::Invalid(errors)) => {
            let entered = Entered {
                name: form.name,
                errors,
                ..Entered::default()
            };
            report_page((&state, ctx, &s.subject), of, id, entered).await
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/reports/{id}/people/remove`.
async fn remove_person(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    Form(form): Form<PersonForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    state.services.report(&s.subject, of, id).await?;
    let removed = state
        .services
        .remove_from_report(&s.subject, of, id, &form.name);
    match removed.await {
        // Somebody else may have been faster.
        Ok(()) | Err(ServiceError::NotFound) => Ok(to_report(&ns, &repo, id)),
        Err(e) => Err(e.into()),
    }
}

#[derive(Template)]
#[template(path = "repo/report_publish.html")]
struct PublishPage {
    header: RepoHeader,
    ctx: PageCtx,
    list: String,
    base: String,
    title: String,
    /// Who can see the issue then.
    audience: &'static str,
    reporter: Option<String>,
    comments: usize,
    authors: String,
    files: Vec<String>,
    /// Its titles before this one.
    earlier: Vec<String>,
    has_people: bool,
    /// The version that this page shows.
    version: i32,
    /// Somebody has changed it since the page before this one.
    is_changed: bool,
}

/// `GET …/reports/{id}/publish`: what will be public.
async fn publish_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
) -> Result<Response, AppError> {
    let id = parsed(&id)?;
    publish_page((&state, ctx, &s.subject), (&ns, &repo), id, false).await
}

async fn publish_page(
    (state, ctx, subject): (&AppState, PageCtx, &Subject),
    of: (&str, &str),
    id: ReportId,
    is_changed: bool,
) -> Result<Response, AppError> {
    let services = &state.services;
    let (a, seen) = services.report(subject, of, id).await?;
    if !seen.can_manage {
        return Err(AppError::forbidden());
    }
    let whole = services.whole_report(&seen).await?;
    let comments = whole.comments.iter().filter(|c| c.deleted_at.is_none());
    let comments: Vec<&Comment> = comments.collect();
    let mut authors: Vec<&str> = comments
        .iter()
        .filter_map(|c| c.author.as_deref())
        .collect();
    authors.sort_unstable();
    authors.dedup();
    let mut earlier: Vec<String> = Vec::new();
    for event in whole.events.iter().filter(|e| e.kind == "renamed") {
        let title = event.data["from"].as_str().unwrap_or_default();
        if title != seen.report.title && !earlier.iter().any(|t| t == title) {
            earlier.push(title.to_owned());
        }
    }
    let page = render(&PublishPage {
        header: RepoHeader::load(state, &a, subject, "reports").await,
        ctx,
        list: list_path(&a),
        base: report_path(&a, id),
        title: seen.report.title,
        audience: match a.repo.visibility {
            Visibility::Public => "everybody",
            Visibility::Internal => "everybody with an account here",
            Visibility::Private => "everybody who can read this repository",
        },
        reporter: seen.report.reporter,
        comments: comments.len(),
        authors: authors.join(", "),
        files: whole.files.into_iter().map(|f| f.filename).collect(),
        earlier,
        has_people: !whole.people.is_empty(),
        version: seen.report.version,
        is_changed,
    });
    Ok(if is_changed {
        (StatusCode::CONFLICT, page).into_response()
    } else {
        page
    })
}

#[derive(Deserialize)]
struct PublishForm {
    /// The version that the page has shown.
    #[serde(default)]
    version: i32,
}

/// `POST …/reports/{id}/publish`.
async fn publish(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, id)): OneReport,
    ctx: PageCtx,
    Form(form): Form<PublishForm>,
) -> Result<Response, AppError> {
    let (of, id) = ((ns.as_str(), repo.as_str()), parsed(&id)?);
    let published = state
        .services
        .publish_report(&s.subject, of, id, form.version);
    match published.await {
        Ok(issue) => Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{issue}")).into_response()),
        Err(ServiceError::Conflict(why)) if why.code == ConflictCode::ReportChanged => {
            publish_page((&state, ctx, &s.subject), of, id, true).await
        }
        Err(e) => Err(e.into()),
    }
}

/// `POST …/reports/{id}/files`, for the editor.
async fn upload(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, id)): OneReport,
    req: Request,
) -> Result<Response, AppError> {
    let s = session.subject();
    if matches!(s, Subject::Anonymous) {
        return Err(AppError::unauthenticated());
    }
    let (services, of, id) = (&state.services, (ns.as_str(), repo.as_str()), parsed(&id)?);
    // The body is looked at only after the subject was authorized.
    services.report_upload_access(&s, of, id).await?;
    let (name, staged) = receive_file(&state, req).await?;
    let added = services
        .add_report_file(&s, of, id, (&name, staged))
        .await?;
    let (file, warnings) = added;
    let url = report_file_path((&ns, &repo), id, &file);
    let json = Stored::from(&file).json(url, &warnings);
    Ok((StatusCode::CREATED, Json(json)).into_response())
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
    use axum::routing::{get, post};
    let is = Access::Resource;
    Router::new()
        .route_as("/{ns}/{repo}/reports", is, get(list).post(create))
        .route_as("/{ns}/{repo}/reports/new", is, get(new_form))
        .route_as("/{ns}/{repo}/reports/{id}", is, get(show))
        .route_as(
            "/{ns}/{repo}/reports/{id}/edit",
            is,
            get(edit_form).post(save),
        )
        .route_as("/{ns}/{repo}/reports/{id}/comments", is, post(comment))
        .route_as(
            "/{ns}/{repo}/reports/{id}/comments/{comment}/edit",
            is,
            get(comment_form).post(save_comment),
        )
        .route_as(
            "/{ns}/{repo}/reports/{id}/comments/{comment}/delete",
            is,
            post(delete_comment),
        )
        .route_as("/{ns}/{repo}/reports/{id}/state", is, post(set_state))
        .route_as("/{ns}/{repo}/reports/{id}/people", is, post(add_person))
        .route_as(
            "/{ns}/{repo}/reports/{id}/people/remove",
            is,
            post(remove_person),
        )
        .route_as(
            "/{ns}/{repo}/reports/{id}/publish",
            is,
            get(publish_form).post(publish),
        )
        .route_as(
            "/{ns}/{repo}/reports/{id}/files",
            is,
            // The blob writer counts what arrives.
            post(upload).layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/{ns}/{repo}/reports/{id}/files/{file}/{name}",
            is,
            get(download),
        )
}
