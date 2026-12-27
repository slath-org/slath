// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The merge queue of a branch: a page of its own, and a merge request's
//! place in it for the merge box. Both draw it as what it is, a line of
//! changes on top of the branch.

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use slath_core::authz::{Action, Subject};
use slath_db::merge_queue::About;
use slath_db::merge_requests::MergeRequest;
use slath_db::statuses::Status;
use slath_service::ci_open_runs::OpenRun;
use slath_service::ci_times::Left;
use slath_service::merge_queue::Queued;
use slath_service::repos::RepoAccess;
use slath_service::{FieldError, ServiceError};

use super::ci_left;
use super::issues::enc;
use super::merge_requests::{MergeFormInput, checks_summary, mr_page, mr_url, number};
use super::projects::ReadinessBar;
use super::repos::RepoHeader;
use super::{HxRequest, PageCtx, Time, render, render_hx};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// How many of those ahead the merge box shows.
const AHEAD: usize = 2;

/// An entry as a node of the line.
pub(super) struct QueueRow {
    pub number: i32,
    pub title: String,
    pub href: String,
    pub added_by: String,
    pub added: Time,
    pub tone: &'static str,
    /// How far its checks are, or why there are none yet.
    pub words: String,
    /// The same as a bar.
    pub checks: ReadinessBar,
    /// How long they may still take, if that's known.
    pub left: String,
    /// The merge request whose page this is on.
    pub current: bool,
}

impl QueueRow {
    fn new((queued, m): (&Queued, &About), statuses: &[Status], base: &str) -> Self {
        let (tone, words) = match (&queued.candidate, &queued.entry.waits_for) {
            (Some(_), _) => checks_summary(statuses)
                .map_or(("waiting", "No check has started yet".to_owned()), |c| {
                    (c.tone, c.text)
                }),
            (None, Some(why)) => ("waiting", why.clone()),
            (None, None) => ("unknown", "Not tested yet".to_owned()),
        };
        Self {
            number: m.number,
            title: m.title.clone(),
            href: format!("{base}/merge-requests/{}", m.number),
            added_by: m.added_by.clone(),
            added: queued.entry.added_at.into(),
            tone,
            words,
            checks: checks_bar(statuses),
            left: String::new(),
            current: false,
        }
    }
}

fn checks_bar(statuses: &[Status]) -> ReadinessBar {
    let count = |states: &[&str]| {
        let these = statuses.iter().filter(|s| states.contains(&&*s.state));
        i64::try_from(these.count()).unwrap_or_default()
    };
    ReadinessBar::of(&[
        ("done", count(&["success"]), "passed"),
        ("blocking", count(&["failure", "error"]), "failed"),
        ("waiting", count(&["pending"]), "running"),
    ])
}

/// How long the longest of these runs may still take.
fn longest(runs: &[OpenRun]) -> String {
    let left = runs.iter().filter_map(|run| run.left);
    let longest = left.max_by_key(|left| match *left {
        Left::About(seconds) | Left::Between(_, seconds) => seconds,
        Left::Overdue => i64::MAX,
    });
    longest.map(ci_left::of_run).unwrap_or_default()
}

/// The entries of a queue on top of their branch, next to land first.
pub(super) struct QueueLine {
    pub branch: String,
    /// How many of the first aren't shown.
    pub hidden: usize,
    pub rows: Vec<QueueRow>,
}

/// A merge request's place in its queue.
pub(super) struct QueuePlace {
    pub line: QueueLine,
    /// "2nd".
    pub nth: String,
    pub length: usize,
    /// It can't be tested before one ahead has landed or left.
    pub waits: bool,
    /// One of its checks has failed, maybe because of one ahead.
    pub has_failed: bool,
    /// The whole queue.
    pub href: String,
    pub may_leave: bool,
}

impl QueuePlace {
    /// What has to happen before it lands.
    pub fn reason(&self) -> String {
        if self.waits {
            "It's tested once what's ahead has landed or left.".to_owned()
        } else if self.has_failed {
            "A check failed. A change ahead may be the cause, so that counts only once those have landed or left."
                .to_owned()
        } else {
            let branch = &self.line.branch;
            format!("It lands on {branch} once its checks have passed there.")
        }
    }
}

/// "1st", "2nd", "11th".
fn nth(n: usize) -> String {
    let end = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

fn queue_href(base: &str, branch: &str) -> String {
    format!("{base}/merge-queue?branch={}", enc(branch))
}

/// Draws `entries`, with the checks of what's tested for them.
async fn rows(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
    entries: &[(Queued, About)],
) -> Result<Vec<QueueRow>, AppError> {
    let base = format!("/{}/{}", a.repo.namespace, a.repo.name);
    let candidates = entries.iter().filter_map(|(q, _)| q.candidate.clone());
    let candidates: Vec<String> = candidates.collect();
    let services = &state.services;
    let statuses = services.statuses_of_commits(a.repo.id, &candidates).await?;
    let mut rows = Vec::with_capacity(entries.len());
    for (queued, m) in entries {
        let commit = queued.candidate.as_deref();
        let of = commit.and_then(|oid| statuses.get(oid));
        let of = of.map(Vec::as_slice).unwrap_or_default();
        let mut row = QueueRow::new((queued, m), of, &base);
        if let Some(commit) = commit {
            row.left = longest(&services.open_ci_runs_on(subject, a, commit).await?);
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Where `m` is in its queue, with those right ahead; `None` if it's in
/// none.
pub(super) async fn place(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
    m: &MergeRequest,
) -> Result<Option<QueuePlace>, AppError> {
    let services = &state.services;
    let Some(own) = services.mr_queued(m).await? else {
        return Ok(None);
    };
    let (ns, repo) = (a.repo.namespace.as_str(), a.repo.name.as_str());
    let branch = own.entry.target_branch.as_str();
    let mut queue = services
        .merge_queue(subject, (ns, repo), Some(branch))
        .await?;
    let own_at = own.position - 1;
    let from = own_at.saturating_sub(AHEAD);
    // Empty if it's so far back that the queue's page doesn't show it.
    queue.entries.truncate(own_at + 1);
    let near = queue.entries.get(from..).unwrap_or_default();
    let mut rows = rows(state, subject, a, near).await?;
    for row in &mut rows {
        row.current = row.number == m.number;
    }
    let mut own_row = rows.iter().filter(|row| row.current);
    Ok(Some(QueuePlace {
        nth: nth(own.position),
        // The first one leaves then.
        has_failed: own_at > 0 && own_row.any(|row| row.tone == "blocking"),
        waits: own.candidate.is_none() && own.entry.waits_for.is_some(),
        length: own.length,
        href: queue_href(&format!("/{ns}/{repo}"), branch),
        may_leave: services.may_leave_queue(subject, a, &own.entry),
        line: QueueLine {
            branch: own.entry.target_branch,
            hidden: from,
            rows,
        },
    }))
}

struct QueueLive {
    /// The page's own address, to ask again.
    href: String,
    line: QueueLine,
    /// How many wait behind those shown.
    more: usize,
    /// How long an entry may wait for its checks, in words; empty without a
    /// queue.
    wait: String,
}

#[derive(Template)]
#[template(path = "repo/merge_queue_live.html")]
struct QueueLivePage<'a> {
    ctx: &'a PageCtx,
    live: &'a QueueLive,
}

#[derive(Template)]
#[template(path = "repo/merge_queue.html")]
struct QueuePage {
    ctx: PageCtx,
    header: RepoHeader,
    live: QueueLive,
    /// The branches with a queue: name, address, and how many wait.
    queues: Vec<(String, String, i64)>,
}

#[derive(Deserialize)]
struct QueueQuery {
    branch: Option<String>,
}

fn wait_words(minutes: i32) -> String {
    match (minutes / 60, minutes % 60) {
        (1, 0) => "1 hour".to_owned(),
        (hours, 0) => format!("{hours} hours"),
        _ => format!("{minutes} minutes"),
    }
}

/// `GET …/merge-queue?branch=`: who waits to land on a branch.
async fn queue_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<QueueQuery>,
) -> Result<Response, AppError> {
    let (subject, services) = (session.subject(), &state.services);
    let queue = services
        .merge_queue(&subject, (&ns, &repo), q.branch.as_deref())
        .await?;
    let a = services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let base = format!("/{}/{}", a.repo.namespace, a.repo.name);
    let live = QueueLive {
        href: queue_href(&base, &queue.branch),
        more: queue.length.saturating_sub(queue.entries.len()),
        wait: queue.minutes.map(wait_words).unwrap_or_default(),
        line: QueueLine {
            rows: rows(&state, &subject, &a, &queue.entries).await?,
            branch: queue.branch,
            hidden: 0,
        },
    };
    if hx.partial {
        let live = QueueLivePage {
            ctx: &ctx,
            live: &live,
        };
        return Ok(render_hx(hx, &live, &live));
    }
    let queues = services.merge_queues(&a).await?.into_iter();
    let queues = queues.map(|(branch, waiting)| {
        let href = format!("?branch={}", enc(&branch));
        (branch, href, waiting)
    });
    Ok(render(&QueuePage {
        queues: queues.collect(),
        header: RepoHeader::load(&state, &a, &subject, super::merge_requests::TAB).await,
        live,
        ctx,
    }))
}

/// Shows why something didn't work next to the merge box.
fn refused(e: ServiceError) -> Result<Vec<FieldError>, AppError> {
    match e {
        ServiceError::Invalid(errors) => Ok(errors),
        ServiceError::Conflict(why) => Ok(vec![FieldError {
            field: "merge".into(),
            code: "conflict".into(),
            message: why.detail,
        }]),
        e => Err(e.into()),
    }
}

/// `POST …/merge-requests/{n}/queue`: it lands as the viewer once it's its
/// turn.
async fn add(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<MergeFormInput>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let input = f.into();
    match state
        .services
        .queue_mr(&s.subject, (&ns, &repo, n), &input)
        .await
    {
        Ok(_) => Ok(Redirect::to(&mr_url(&ns, &repo, n, "?status=queued")).into_response()),
        Err(e) => mr_page(&state, ctx, &s.subject, (&ns, &repo, n), None, refused(e)?).await,
    }
}

/// `POST …/merge-requests/{n}/queue/leave`.
async fn leave(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let n = number(&n)?;
    let of = (ns.as_str(), repo.as_str(), n);
    state.services.unqueue_mr(&s.subject, of).await?;
    Ok(Redirect::to(&mr_url(&ns, &repo, n, "?status=left_queue")).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/{ns}/{repo}/merge-queue",
            Access::Resource,
            get(queue_page),
        )
        .route_as(
            "/{ns}/{repo}/merge-requests/{n}/queue",
            Access::Resource,
            post(add),
        )
        .route_as(
            "/{ns}/{repo}/merge-requests/{n}/queue/leave",
            Access::Resource,
            post(leave),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_waiting_times_read_as_words() {
        let places = [1, 2, 3, 4, 11, 12, 13, 21, 22, 103, 111, 112];
        assert_eq!(
            places.map(nth).join(" "),
            "1st 2nd 3rd 4th 11th 12th 13th 21st 22nd 103rd 111th 112th"
        );
        let times = [5, 60, 90, 120, 1440].map(wait_words);
        assert_eq!(
            times.join(", "),
            "5 minutes, 1 hour, 90 minutes, 2 hours, 24 hours"
        );
    }

    #[test]
    fn a_branch_name_is_escaped_in_the_address() {
        assert_eq!(
            queue_href("/a/b", "release/1&2"),
            "/a/b/merge-queue?branch=release%2F1%262"
        );
    }
}
