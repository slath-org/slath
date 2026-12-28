// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Issue pages: list, new, view with timeline, edit, close/reopen, and
//! comments.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_markup::refs::RefContext;
use slath_service::issues::{IssuePerms, NewIssue, TimelineItem};
use slath_service::labels::FilterInput;
use slath_service::repos::RepoAccess;
use slath_service::templates::StartsWith;
use slath_service::{FieldError, ServiceError};

use super::issue_templates::{Beginning, ChoosePage, MistakeRow, beginning, mistakes};
use super::repos::RepoHeader;
use super::settings::error_for;
use super::{MarkupHtml, PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

const PER_PAGE: i64 = 50;

fn issue_url(a: &RepoAccess, n: i32, rest: &str) -> String {
    format!("/{}/{}/issues/{n}{rest}", a.repo.namespace, a.repo.name)
}

fn ref_ctx(a: &RepoAccess) -> RefContext {
    RefContext {
        ns: a.repo.namespace.clone(),
        repo: a.repo.name.clone(),
    }
}

/// An issue in a list (`repo/issue_row.html`).
pub(super) struct IssueRow {
    pub(super) labels: Vec<slath_db::labels::Label>,
    pub(super) assignees: Vec<String>,
    pub(super) number: i32,
    pub(super) title: String,
    pub(super) state: String,
    pub(super) icon: &'static str,
    pub(super) author: Option<String>,
    pub(super) created: Time,
    pub(super) comments: i64,
}

/// The rows of issues for a list, with their labels and assignees from
/// `meta`.
pub(super) fn issue_rows(
    items: Vec<slath_db::issues::Issue>,
    meta: &mut slath_service::labels::IssueMeta,
) -> Vec<IssueRow> {
    items
        .into_iter()
        .map(|i| IssueRow {
            icon: if i.state == "open" {
                "circle-dot"
            } else {
                "circle-check"
            },
            labels: meta.labels.remove(&i.id).unwrap_or_default(),
            assignees: meta.assignees.remove(&i.id).unwrap_or_default(),
            number: i.number,
            title: i.title,
            state: i.state,
            author: i.author,
            created: i.created_at.into(),
            comments: i.comments,
        })
        .collect()
}

#[derive(Template)]
#[template(path = "repo/issues.html")]
struct ListPage {
    ctx: PageCtx,
    header: RepoHeader,
    issues: Vec<IssueRow>,
    state: String,
    open: i64,
    closed: i64,
    can_create: bool,
    /// How many private reports are open, for those who see any.
    reports: Option<i64>,
    next: Option<String>,
    q: ListQuery,
    /// The filter and order as a query string without the state.
    query: String,
    /// The filter alone, without the order.
    filters: String,
    milestones: Vec<String>,
    /// The repository's projects, for the filter; empty hides it.
    projects: Vec<String>,
    filtered: bool,
}

impl ListPage {
    fn label_href(&self, name: &str) -> String {
        super::labels::filter_href(&self.header.namespace, &self.header.name, "labels", name)
    }
}

/// The filter and order of an issue or merge request list, from its query
/// string.
#[derive(Deserialize, Default, Clone)]
pub(super) struct ListQuery {
    pub(super) state: Option<String>,
    pub(super) page: Option<i64>,
    /// Comma-separated; items must have all of them.
    #[serde(default)]
    pub(super) labels: String,
    #[serde(default)]
    pub(super) assignee: String,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) milestone: String,
    /// A project's name.
    #[serde(default)]
    pub(super) project: String,
    /// `created` (default) or `updated`.
    #[serde(default)]
    pub(super) sort: String,
    /// A merge request list's built-in view (its key); empty: all. Issue
    /// lists have none.
    #[serde(default)]
    pub(super) view: String,
}

/// Percent-encodes a query parameter value.
pub(super) fn enc(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl ListQuery {
    pub(super) fn input(&self, state: &str) -> FilterInput {
        FilterInput {
            state: Some(state.to_owned()),
            labels: self.labels.split(',').map(str::to_owned).collect(),
            assignee: Some(self.assignee.clone()),
            author: Some(self.author.clone()),
            milestone: Some(self.milestone.clone()),
            project: Some(self.project.clone()),
            sort_updated: self.sort == "updated",
        }
    }

    /// The filter and order as `&key=value` pairs (empty values left out).
    pub(super) fn query(&self) -> String {
        let sort = if self.sort_updated() {
            "&sort=updated"
        } else {
            ""
        };
        format!("{}{sort}", self.filters())
    }

    /// The filter alone as `&key=value` pairs (empty values left out).
    pub(super) fn filters(&self) -> String {
        [
            ("labels", &self.labels),
            ("assignee", &self.assignee),
            ("author", &self.author),
            ("milestone", &self.milestone),
            ("project", &self.project),
        ]
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| format!("&{k}={}", enc(v.trim())))
        .collect()
    }

    pub(super) fn sort_updated(&self) -> bool {
        self.sort == "updated"
    }

    /// The order shown, for the sort menu.
    pub(super) fn sort_label(&self) -> &'static str {
        if self.sort_updated() {
            "Recently updated"
        } else {
            "Newest"
        }
    }
}

async fn list(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(mut q): Query<ListQuery>,
) -> Result<Response, AppError> {
    q.view.clear();
    let subject = session.subject();
    let st = match q.state.as_deref() {
        Some("closed") => "closed",
        Some("all") => "all",
        _ => "open",
    };
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let (a, items, (open, closed)) = state
        .services
        .issue_list(
            &subject,
            &ns,
            &repo,
            &q.input(st),
            (page - 1) * PER_PAGE,
            PER_PAGE + 1,
        )
        .await?;
    let more = items.len() as i64 > PER_PAGE;
    let ids: Vec<uuid::Uuid> = items.iter().take(PER_PAGE as usize).map(|i| i.id).collect();
    let mut meta = state.services.issue_meta(&ids).await?;
    let (_, ms) = state.services.milestones(&subject, &ns, &repo).await?;
    let query = q.query();
    let filters = q.filters();
    // Issues keep the name of a project that went away; it stays a choice
    // while the list filters by it.
    let mut projects = state.services.project_names(&a).await;
    let chosen = q.project.trim();
    if !chosen.is_empty() && !projects.iter().any(|p| p == chosen) {
        projects.push(chosen.to_owned());
    }
    Ok(render(&ListPage {
        milestones: ms.into_iter().map(|m| m.title).collect(),
        projects,
        filtered: !filters.is_empty(),
        filters,
        header: RepoHeader::load(&state, &a, &subject, "issues").await,
        can_create: a.can(&subject, Action::IssueCreate),
        reports: state.services.open_reports(&subject, &a).await?,
        issues: issue_rows(
            items.into_iter().take(PER_PAGE as usize).collect(),
            &mut meta,
        ),
        state: st.to_owned(),
        open,
        closed,
        next: more.then(|| format!("?state={st}{query}&page={}", page + 1)),
        query,
        q,
        ctx,
    }))
}

#[derive(Template)]
#[template(path = "repo/issue_new.html")]
struct NewPage {
    ctx: PageCtx,
    header: RepoHeader,
    title: String,
    body: String,
    /// The repository's projects; empty hides the field.
    projects: Vec<String>,
    /// The project chosen (from `?project=` or the form).
    project: String,
    /// The template it starts from, and what the template sets.
    template: String,
    starts_with: StartsWith,
    mistakes: Vec<MistakeRow>,
    /// Security problems can be reported privately.
    private_reports: bool,
    errors: Vec<FieldError>,
}

impl NewPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

#[derive(Deserialize, Default)]
pub(super) struct NewQuery {
    /// The project the issue starts with, as the project's page links.
    #[serde(default)]
    pub(super) project: String,
    /// The merge request that it's about, as the merge request's page links.
    pub(super) merge_request: Option<i32>,
    /// The template it starts from; empty: none.
    pub(super) template: Option<String>,
}

async fn new_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<NewQuery>,
) -> Result<Response, AppError> {
    let a = state
        .services
        .repo_access(&s.subject, &ns, &repo, Action::IssueCreate)
        .await?;
    if !a.repo.issues_enabled {
        return Err(AppError::not_found());
    }
    let found = state.services.templates(&a).await?;
    let mistakes = mistakes(&state, &s.subject, &a, &found).await?;
    let header = RepoHeader::load(&state, &a, &s.subject, "issues").await;
    let about = q
        .merge_request
        .map(|number| format!("About !{number}:\n\n"));
    let (mut title, mut body) = (String::new(), about.unwrap_or_default());
    let (mut template, mut starts_with) = (String::new(), StartsWith::default());
    match beginning(&a, &found, &q) {
        Beginning::Choose(choices) => {
            return Ok(render(&ChoosePage {
                ctx,
                header,
                choices,
                private_reports: a.repo.private_reports,
                mistakes,
            }));
        }
        Beginning::With(from) => {
            if !from.title.is_empty() {
                title = format!("{} ", from.title);
            }
            body += &from.body;
            template.clone_from(&from.id);
            let services = &state.services;
            starts_with = services.template_starts_with(&s.subject, &a, from).await?;
        }
        Beginning::Blank => {}
    }
    Ok(render(&NewPage {
        header,
        ctx,
        title,
        body,
        template,
        starts_with,
        mistakes,
        projects: state.services.project_names(&a).await,
        project: q.project,
        private_reports: a.repo.private_reports,
        errors: Vec::new(),
    }))
}

#[derive(Deserialize)]
struct IssueForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    template: String,
}

async fn create(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo)): Path<(String, String)>,
    Form(f): Form<IssueForm>,
) -> Result<Response, AppError> {
    let new = NewIssue {
        title: &f.title,
        body: &f.body,
        project: Some(&f.project),
        template: Some(&f.template),
    };
    let services = &state.services;
    match services
        .create_issue_in(&s.subject, (&ns, &repo), &new)
        .await
    {
        Ok(issue) => {
            Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{}", issue.number)).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            let a = state
                .services
                .repo_access(&s.subject, &ns, &repo, Action::RepoRead)
                .await?;
            // Without the template, if it's gone since the form was opened.
            let found = services.templates(&a).await?;
            let mut starts_with = StartsWith::default();
            let template = found.issue(&f.template);
            if let Some(from) = template {
                starts_with = services.template_starts_with(&s.subject, &a, from).await?;
            }
            let mut res = render(&NewPage {
                template: template.map(|from| from.id.clone()).unwrap_or_default(),
                starts_with,
                mistakes: Vec::new(),
                header: RepoHeader::load(&state, &a, &s.subject, "issues").await,
                ctx,
                title: f.title,
                body: f.body,
                projects: state.services.project_names(&a).await,
                project: f.project,
                private_reports: a.repo.private_reports,
                errors,
            });
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        Err(e) => Err(e.into()),
    }
}

struct CommentView {
    id: String,
    /// `None` when the account was deleted.
    author: Option<String>,
    created: Time,
    edited: bool,
    deleted: bool,
    hidden: bool,
    own: bool,
    html: MarkupHtml,
    html_empty: bool,
}

struct EventView {
    icon: &'static str,
    /// `None` when the account was deleted.
    actor: Option<String>,
    text: String,
    /// The account the event names after `text` (assigned, unassigned).
    user: Option<String>,
    link: Option<String>,
    link_text: String,
    created: Time,
}

enum TimelineView {
    Comment(CommentView),
    Event(EventView),
}

fn event_view(
    e: slath_db::issues::Event,
    source: Option<slath_service::cross_refs::RefSource>,
) -> Option<EventView> {
    let str_of = |k: &str| {
        e.data
            .get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let mut user = None;
    let (icon, text, link, link_text) = match e.kind.as_str() {
        "closed" => {
            let text = match str_of("reason").as_str() {
                "not_planned" => "closed this as not planned",
                "duplicate" => "closed this as a duplicate",
                _ => "closed this as completed",
            };
            // Closed by a commit or a merge request the viewer can read.
            match source {
                Some(s) => (
                    "circle-check",
                    format!("{text} in"),
                    Some(s.path()),
                    s.label(),
                ),
                None => ("circle-check", text.to_owned(), None, String::new()),
            }
        }
        "disclosed" => (
            "eye",
            "published this, which was a private report".to_owned(),
            None,
            String::new(),
        ),
        "reopened" => (
            "circle-dot",
            "reopened this".to_owned(),
            None,
            String::new(),
        ),
        "renamed" => (
            "pencil",
            format!(
                "changed the title from “{}” to “{}”",
                str_of("from"),
                str_of("to")
            ),
            None,
            String::new(),
        ),
        "plan_submitted" | "plan_approved" => (
            "list-todo",
            plan_event_text(&e.kind, &e.data),
            None,
            String::new(),
        ),
        "referenced" => {
            let s = source?;
            (
                "link",
                "mentioned this in".to_owned(),
                Some(s.path()),
                s.label(),
            )
        }
        "labeled" => (
            "tag",
            format!("added the label {}", str_of("label")),
            None,
            String::new(),
        ),
        "unlabeled" => (
            "tag",
            format!("removed the label {}", str_of("label")),
            None,
            String::new(),
        ),
        "assigned" | "unassigned" => {
            user = Some(str_of("user")).filter(|u| !u.is_empty());
            ("user", e.kind.clone(), None, String::new())
        }
        "milestoned" => (
            "flag",
            format!("added this to the milestone {}", str_of("milestone")),
            None,
            String::new(),
        ),
        "demilestoned" => (
            "flag",
            format!("removed this from the milestone {}", str_of("milestone")),
            None,
            String::new(),
        ),
        "project_changed" => (
            "folder",
            match (str_of("from"), str_of("to")) {
                (f, t) if f.is_empty() => format!("added this to the project {t}"),
                (f, t) if t.is_empty() => format!("removed this from the project {f}"),
                (f, t) => format!("moved this from the project {f} to {t}"),
            },
            None,
            String::new(),
        ),
        _ => return None,
    };
    Some(EventView {
        icon,
        actor: e.actor,
        text,
        user,
        link,
        link_text,
        created: e.created_at.into(),
    })
}

#[derive(Template)]
#[template(path = "repo/issue.html")]
struct IssuePage {
    ctx: PageCtx,
    header: RepoHeader,
    issue: slath_db::issues::Issue,
    created: Time,
    /// When the issue last changed (edits, comments, state), if later than its creation.
    updated: Option<Time>,
    state_icon: &'static str,
    reason_text: &'static str,
    body_html: MarkupHtml,
    body_empty: bool,
    timeline: Vec<TimelineView>,
    perms: IssuePerms,
    message: Option<&'static str>,
    errors: Vec<FieldError>,
    labels: Vec<slath_db::labels::Label>,
    assignees: Vec<String>,
    milestone: Option<String>,
    /// For triagers: every label of the repository and whether it's set.
    label_choices: Vec<(slath_db::labels::Label, bool)>,
    milestone_choices: Vec<String>,
    /// The repository's projects now: the sidebar's choices, and whether
    /// the issue's project still is one (then it links to its page).
    projects: Vec<String>,
    /// The viewer gets notifications about this issue (signed-in viewers only).
    subscribed: Option<bool>,
    /// Its work order, or the link to delegate it.
    work_order: Option<super::work_orders::Side>,
}

impl IssuePage {
    fn label_href(&self, name: &str) -> String {
        super::labels::filter_href(&self.header.namespace, &self.header.name, "labels", name)
    }
}

#[derive(Deserialize, Default)]
struct StatusQuery {
    status: Option<String>,
}

pub(super) async fn issue_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    (ns, repo, number): (&str, &str, i32),
    message: Option<&'static str>,
    errors: Vec<FieldError>,
) -> Result<Response, AppError> {
    let (a, issue) = state.services.issue(subject, ns, repo, number).await?;
    let rc = ref_ctx(&a);
    let body_html = state
        .services
        .render_markdown(subject, Some(&rc), &issue.body)
        .await?;
    let mut timeline = Vec::new();
    for item in state.services.issue_timeline(subject, &a, &issue).await? {
        match item {
            TimelineItem::Comment {
                comment,
                html,
                hidden,
                own,
            } => timeline.push(TimelineView::Comment(CommentView {
                id: comment.id.to_string(),
                author: comment.author.clone(),
                created: comment.created_at.into(),
                edited: comment.edited_at.is_some(),
                deleted: comment.deleted_at.is_some(),
                hidden,
                own,
                html_empty: html.is_empty(),
                html: MarkupHtml::from_markup(html),
            })),
            TimelineItem::Event(e, source) => {
                if let Some(v) = event_view(e, source) {
                    timeline.push(TimelineView::Event(v));
                }
            }
        }
    }
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let perms = state.services.issue_perms(subject, &a, &issue);
    let mut meta = state.services.issue_meta(&[issue.id]).await?;
    let labels = meta.labels.remove(&issue.id).unwrap_or_default();
    let (_, ms) = state.services.milestones(subject, ns, repo).await?;
    let milestone = ms
        .iter()
        .find(|m| Some(m.id) == issue.milestone_id)
        .map(|m| m.title.clone());
    let (label_choices, milestone_choices) = if perms.triage {
        let (_, all) = state.services.labels(subject, ns, repo).await?;
        (
            all.into_iter()
                .map(|l| {
                    let on = labels.iter().any(|x| x.id == l.id);
                    (l, on)
                })
                .collect(),
            ms.iter()
                .filter(|m| m.state == "open" || Some(m.id) == issue.milestone_id)
                .map(|m| m.title.clone())
                .collect(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let projects = state.services.project_names(&a).await;
    let subscribed = if matches!(subject, Subject::Anonymous) {
        None
    } else {
        state.services.mark_issue_read(subject, &issue).await;
        Some(state.services.issue_notified(subject, &a, &issue).await)
    };
    let work_order = super::work_orders::side(
        state,
        subject,
        &a,
        ("issues", issue.number, issue.id),
        issue.state == "open",
    )
    .await?;
    let mut res = render(&IssuePage {
        work_order,
        subscribed,
        header: RepoHeader::load(state, &a, subject, "issues").await,
        assignees: meta.assignees.remove(&issue.id).unwrap_or_default(),
        labels,
        milestone,
        label_choices,
        milestone_choices,
        projects,
        perms,
        updated: (issue.updated_at - issue.created_at > time::Duration::minutes(1))
            .then(|| issue.updated_at.into()),
        created: issue.created_at.into(),
        state_icon: if issue.state == "open" {
            "circle-dot"
        } else {
            "circle-check"
        },
        reason_text: match issue.state_reason.as_deref() {
            Some("not_planned") => "not planned",
            Some("duplicate") => "duplicate",
            _ => "completed",
        },
        body_empty: body_html.trim().is_empty(),
        body_html: MarkupHtml::from_markup(body_html),
        timeline,
        issue,
        message,
        errors,
        ctx,
    });
    *res.status_mut() = status;
    Ok(res)
}

fn number(s: &str) -> Result<i32, AppError> {
    s.parse::<i32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(AppError::not_found)
}

async fn view(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, AppError> {
    let message = match q.status.as_deref() {
        Some("saved") => Some("Issue saved."),
        _ => None,
    };
    let subject = session.subject();
    let n = number(&n)?;
    match issue_page(&state, ctx, &subject, (&ns, &repo, n), message, Vec::new()).await {
        // Issues and merge requests share numbers.
        Err(e) if e.0.status == StatusCode::NOT_FOUND => {
            match super::merge_requests::issue_redirect(&state, &subject, &ns, &repo, n).await {
                Some(r) => Ok(r),
                None => Err(e),
            }
        }
        r => r,
    }
}

/// `/{ns}/{repo}/{n}`: a number leads to the issue or merge request.
async fn by_number(
    State(state): State<AppState>,
    session: MaybeSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    if let Some(r) =
        super::merge_requests::issue_redirect(&state, &session.subject(), &ns, &repo, n).await
    {
        return Ok(r);
    }
    Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}")).into_response())
}

#[derive(Template)]
#[template(path = "repo/issue_edit.html")]
struct EditPage {
    ctx: PageCtx,
    header: RepoHeader,
    /// The path line's levels: (link, name).
    levels: Vec<(String, String)>,
    heading: String,
    action: String,
    back: String,
    title: Option<String>,
    body: String,
    errors: Vec<FieldError>,
}

/// The path line of an issue's edit pages: Issues, then the issue.
fn levels(a: &RepoAccess, n: i32) -> Vec<(String, String)> {
    vec![
        (
            format!("/{}/{}/issues", a.repo.namespace, a.repo.name),
            "Issues".to_owned(),
        ),
        (issue_url(a, n, ""), format!("#{n}")),
    ]
}

impl EditPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

async fn edit_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let (a, issue) = state
        .services
        .issue(&s.subject, &ns, &repo, number(&n)?)
        .await?;
    if !state.services.issue_perms(&s.subject, &a, &issue).edit {
        return Err(AppError::forbidden());
    }
    Ok(render(&EditPage {
        header: RepoHeader::load(&state, &a, &s.subject, "issues").await,
        levels: levels(&a, issue.number),
        heading: format!("Edit issue #{}", issue.number),
        action: issue_url(&a, issue.number, "/edit"),
        back: issue_url(&a, issue.number, ""),
        title: Some(issue.title),
        body: issue.body,
        errors: Vec::new(),
        ctx,
    }))
}

async fn edit(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<IssueForm>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    match state
        .services
        .edit_issue(&s.subject, &ns, &repo, n, &f.title, &f.body)
        .await
    {
        Ok(()) => {
            Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}?status=saved")).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            let (a, _) = state.services.issue(&s.subject, &ns, &repo, n).await?;
            let mut res = render(&EditPage {
                header: RepoHeader::load(&state, &a, &s.subject, "issues").await,
                levels: levels(&a, n),
                heading: format!("Edit issue #{n}"),
                action: issue_url(&a, n, "/edit"),
                back: issue_url(&a, n, ""),
                title: Some(f.title),
                body: f.body,
                errors,
                ctx,
            });
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct StateForm {
    #[serde(default)]
    state: String,
    reason: Option<String>,
}

async fn set_state(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<StateForm>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    state
        .services
        .set_issue_state(
            &s.subject,
            &ns,
            &repo,
            n,
            f.state == "open",
            f.reason.as_deref(),
        )
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}")).into_response())
}

#[derive(Deserialize)]
struct CommentForm {
    #[serde(default)]
    body: String,
    /// "Comment and close" (`closed`) or "Comment and reopen" (`open`).
    #[serde(default)]
    state: Option<String>,
}

async fn comment(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<CommentForm>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let change = f
        .state
        .as_deref()
        .filter(|s| matches!(*s, "closed" | "open"));
    // With a state change, the comment is optional.
    let added = if change.is_some() && f.body.trim().is_empty() {
        Ok(None)
    } else {
        state
            .services
            .add_issue_comment(&s.subject, &ns, &repo, n, &f.body)
            .await
            .map(Some)
    };
    let added = match (added, change) {
        (Ok(c), Some(to)) => {
            let open = to == "open";
            state
                .services
                .set_issue_state(
                    &s.subject,
                    &ns,
                    &repo,
                    n,
                    open,
                    (!open).then_some("completed"),
                )
                .await
                .map(|()| c)
        }
        (r, None) => r,
        (Err(e), Some(_)) => Err(e),
    };
    match added {
        Ok(Some(c)) => {
            Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}#comment-{}", c.id)).into_response())
        }
        Ok(None) => Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}")).into_response()),
        Err(ServiceError::Invalid(errors)) => {
            issue_page(&state, ctx, &s.subject, (&ns, &repo, n), None, errors).await
        }
        Err(e) => Err(e.into()),
    }
}

fn comment_id(s: &str) -> Result<uuid::Uuid, AppError> {
    s.parse().map_err(|_| AppError::not_found())
}

async fn comment_edit_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, id)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let id = comment_id(&id)?;
    let (a, issue) = state.services.issue(&s.subject, &ns, &repo, n).await?;
    let c = state
        .services
        .issue_timeline(&s.subject, &a, &issue)
        .await?
        .into_iter()
        .find_map(|t| match t {
            TimelineItem::Comment {
                comment, own: true, ..
            } if comment.id == id && comment.deleted_at.is_none() => Some(comment),
            _ => None,
        })
        .ok_or_else(AppError::not_found)?;
    Ok(render(&EditPage {
        header: RepoHeader::load(&state, &a, &s.subject, "issues").await,
        levels: levels(&a, n),
        heading: "Edit comment".to_owned(),
        action: issue_url(&a, n, &format!("/comments/{id}/edit")),
        back: issue_url(&a, n, &format!("#comment-{id}")),
        title: None,
        body: c.body,
        errors: Vec::new(),
        ctx,
    }))
}

async fn comment_edit(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, id)): Path<(String, String, String, String)>,
    Form(f): Form<CommentForm>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let id = comment_id(&id)?;
    match state
        .services
        .edit_issue_comment(&s.subject, &ns, &repo, id, &f.body)
        .await
    {
        Ok(()) => {
            Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}#comment-{id}")).into_response())
        }
        Err(ServiceError::Invalid(errors)) => {
            let (a, _) = state.services.issue(&s.subject, &ns, &repo, n).await?;
            let mut res = render(&EditPage {
                header: RepoHeader::load(&state, &a, &s.subject, "issues").await,
                levels: levels(&a, n),
                heading: "Edit comment".to_owned(),
                action: issue_url(&a, n, &format!("/comments/{id}/edit")),
                back: issue_url(&a, n, &format!("#comment-{id}")),
                title: None,
                body: f.body,
                errors,
                ctx,
            });
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(res)
        }
        Err(e) => Err(e.into()),
    }
}

async fn comment_op(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, id, op)): Path<(String, String, String, String, String)>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let id = comment_id(&id)?;
    match op.as_str() {
        "delete" => {
            state
                .services
                .delete_issue_comment(&s.subject, &ns, &repo, id)
                .await?
        }
        "hide" => {
            state
                .services
                .hide_issue_comment(&s.subject, &ns, &repo, id, true)
                .await?
        }
        "unhide" => {
            state
                .services
                .hide_issue_comment(&s.subject, &ns, &repo, id, false)
                .await?
        }
        _ => return Err(AppError::not_found()),
    }
    Ok(Redirect::to(&format!("/{ns}/{repo}/issues/{n}")).into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/{ns}/{repo}/issues",
            Access::Resource,
            get(list).post(create),
        )
        .route_as("/{ns}/{repo}/issues/new", Access::Resource, get(new_page))
        .route_as("/{ns}/{repo}/issues/{n}", Access::Resource, get(view))
        .route_as(
            "/{ns}/{repo}/issues/{n}/edit",
            Access::Resource,
            get(edit_page).post(edit),
        )
        .route_as(
            "/{ns}/{repo}/issues/{n}/state",
            Access::Resource,
            post(set_state),
        )
        .route_as(
            "/{ns}/{repo}/issues/{n}/comments",
            Access::Resource,
            post(comment),
        )
        .route_as(
            "/{ns}/{repo}/issues/{n}/comments/{id}/edit",
            Access::Resource,
            get(comment_edit_page).post(comment_edit),
        )
        .route_as(
            "/{ns}/{repo}/issues/{n}/comments/{id}/{op}",
            Access::Resource,
            post(comment_op),
        )
        .route_as("/{ns}/{repo}/{n}", Access::Resource, get(by_number))
}

/// A work order's plan event, in words: "submitted plan v2 of work order
/// 3" or "approved plan v2 of work order 3".
pub(crate) fn plan_event_text(kind: &str, data: &serde_json::Value) -> String {
    let n = |k: &str| data.get(k).and_then(serde_json::Value::as_i64).unwrap_or(0);
    format!(
        "{} plan v{} of work order {}",
        if kind == "plan_approved" {
            "approved"
        } else {
            "submitted"
        },
        n("version"),
        n("order")
    )
}
