// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Your work's full lists, the tabs beside its overview: merge requests
//! asking for the person's review, their own merge requests, and the
//! issues assigned to them, across the repositories they read, paged.

use askama::Template;
use axum::Router;
use axum::extract::{Query, State};
use axum::response::Response;
use serde::Deserialize;
use slath_service::your_work::{Role, WorkIssue, WorkMr};

use super::projects::ReadinessBar;
use super::{PageCtx, render};
use crate::AppState;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Rows per page of a list.
const PER_PAGE: usize = 50;

#[derive(Deserialize, Default)]
struct PageQuery {
    page: Option<usize>,
}

impl PageQuery {
    fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }
}

/// The pager's links: previous and next page, or empty for none.
fn pager(path: &str, page: usize, more: bool) -> (String, String) {
    let prev = match page {
        1 => String::new(),
        2 => path.to_owned(),
        n => format!("{path}?page={}", n - 1),
    };
    let next = if more {
        format!("{path}?page={}", page + 1)
    } else {
        String::new()
    };
    (prev, next)
}

/// Rows of one readiness tone, under their heading.
struct ToneGroup {
    tone: &'static str,
    label: &'static str,
    /// In all of the list, not only this page.
    count: i64,
    rows: Vec<WorkMr>,
}

#[derive(Template)]
#[template(path = "your_work_mrs.html")]
struct MrsPage {
    ctx: PageCtx,
    title: &'static str,
    tab: &'static str,
    empty: &'static str,
    bar: ReadinessBar,
    groups: Vec<ToneGroup>,
    prev: String,
    next: String,
    /// Rows name the author (others' merge requests).
    by_author: bool,
}

async fn mrs_page(
    state: &AppState,
    ctx: PageCtx,
    s: &RequireSession,
    q: &PageQuery,
    role: Role,
) -> Result<Response, AppError> {
    let page = q.page();
    let list = state
        .services
        .work_mrs(&s.0.subject, role, (page - 1) * PER_PAGE, PER_PAGE)
        .await?;
    let c = list.readiness;
    let mut groups: Vec<ToneGroup> = [
        ("done", "Ready to merge", c.ready),
        ("blocking", "Blocked", c.blocking),
        ("waiting", "Waiting", c.waiting),
        ("unknown", "Not checked yet", c.unknown),
    ]
    .into_iter()
    .map(|(tone, label, count)| ToneGroup {
        tone,
        label,
        count,
        rows: Vec::new(),
    })
    .collect();
    for w in list.items {
        let tone = match w.readiness.as_ref().map(|r| r.tone.as_str()) {
            Some("done") => 0,
            Some("blocking") => 1,
            Some(_) => 2,
            None => 3,
        };
        groups[tone].rows.push(w);
    }
    groups.retain(|g| !g.rows.is_empty());
    let (path, title, tab, empty) = match role {
        Role::Reviewer => (
            "/-/review-requests",
            "Review requests",
            "reviews",
            "Nothing waits for your review.",
        ),
        Role::Author => (
            "/-/merge-requests",
            "Merge requests",
            "mine",
            "You have no open merge requests.",
        ),
    };
    let (prev, next) = pager(path, page, list.more);
    Ok(render(&MrsPage {
        ctx,
        title,
        tab,
        empty,
        bar: ReadinessBar::new(c),
        groups,
        prev,
        next,
        by_author: role == Role::Reviewer,
    }))
}

/// `GET /-/review-requests`: open merge requests asking for the person's
/// review, directly or through a team.
async fn reviews(
    State(state): State<AppState>,
    ctx: PageCtx,
    s: RequireSession,
    Query(q): Query<PageQuery>,
) -> Result<Response, AppError> {
    mrs_page(&state, ctx, &s, &q, Role::Reviewer).await
}

/// `GET /-/merge-requests`: the person's open merge requests.
async fn mine(
    State(state): State<AppState>,
    ctx: PageCtx,
    s: RequireSession,
    Query(q): Query<PageQuery>,
) -> Result<Response, AppError> {
    mrs_page(&state, ctx, &s, &q, Role::Author).await
}

#[derive(Template)]
#[template(path = "your_work_issues.html")]
struct IssuesPage {
    ctx: PageCtx,
    items: Vec<WorkIssue>,
    total: i64,
    prev: String,
    next: String,
}

/// `GET /-/issues`: the open issues assigned to the person.
async fn issues(
    State(state): State<AppState>,
    ctx: PageCtx,
    s: RequireSession,
    Query(q): Query<PageQuery>,
) -> Result<Response, AppError> {
    let page = q.page();
    let list = state
        .services
        .work_issues(&s.0.subject, (page - 1) * PER_PAGE, PER_PAGE)
        .await?;
    let (prev, next) = pager("/-/issues", page, list.more);
    Ok(render(&IssuesPage {
        ctx,
        items: list.items,
        total: list.total,
        prev,
        next,
    }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as("/-/review-requests", Access::Account, get(reviews))
        .route_as("/-/merge-requests", Access::Account, get(mine))
        .route_as("/-/issues", Access::Account, get(issues))
}
