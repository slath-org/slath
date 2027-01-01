// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The merge queue of a branch: a page of its own, and a merge request's
//! place in it for the merge box. Both draw it as what it is, a line of
//! changes on top of the branch.

use std::collections::BTreeSet;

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
use slath_service::merge_queue::{Queue, Queued};
use slath_service::repos::RepoAccess;
use slath_service::{FieldError, ServiceError};

use super::ci_left;
use super::issues::enc;
use super::merge_requests::{
    MergeFormInput, checks_summary, mr_page, mr_url, number, numbers_words,
};
use super::projects::ReadinessBar;
use super::repos::RepoHeader;
use super::{HxRequest, PageCtx, Time, render, render_hx};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// How many of those ahead the merge box shows.
const AHEAD: usize = 2;
/// How many projects of a line are named.
const NAMED: usize = 3;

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
    /// The others tested as the same commit, as far as they aren't shown.
    pub together: String,
    /// How long they may still take, if that's known.
    pub left: String,
    /// It's tested again after a batch with it has failed.
    pub is_split: bool,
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
            together: String::new(),
            left: String::new(),
            is_split: queued.entry.part.is_some(),
            current: false,
        }
    }

    /// Leaves the checks to `last`, the last row of the same batch.
    fn tested_with(self, last: i32) -> Self {
        Self {
            tone: "unknown",
            words: format!("Tested together with !{last}"),
            checks: checks_bar(&[]),
            left: String::new(),
            ..self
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
    /// What the changes of this line touch, if there are others: "web and
    /// api".
    pub touches: String,
    /// How many of the first aren't shown.
    pub hidden: usize,
    pub rows: Vec<QueueRow>,
}

/// A merge request's place in its queue.
pub(super) struct QueuePlace {
    pub line: QueueLine,
    /// "2nd in the merge queue", or with lanes "2nd in the merge queue, for
    /// web".
    pub headline: String,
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
            "It’s tested once what’s ahead has landed or left.".to_owned()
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

/// The projects of a line in words. Whatever is in all lanes makes them one.
fn touches(entries: &[&Queued]) -> String {
    let lanes = entries.iter().filter_map(|q| q.lanes.as_ref());
    if lanes.clone().any(|lanes| lanes.all) {
        return "All projects".to_owned();
    }
    let names: BTreeSet<&str> = lanes
        .flat_map(|lanes| lanes.projects.iter().map(String::as_str))
        .collect();
    let names: Vec<&str> = names.into_iter().collect();
    match names.as_slice() {
        [] => "No files".to_owned(),
        [one] => (*one).to_owned(),
        [some @ .., last] if some.len() < NAMED => format!("{} and {last}", some.join(", ")),
        some => {
            let (shown, more) = some.split_at(NAMED);
            format!("{} and {} more", shown.join(", "), more.len())
        }
    }
}

/// The parts of a queue that have nothing to do with each other, as the
/// places of their entries: whoever waits for somebody is in one with them.
fn lines(entries: &[(Queued, About)]) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for (at, (queued, _)) in entries.iter().enumerate() {
        let waits_for = |i: &usize| match &queued.lanes {
            Some(lanes) => lanes.behind.contains(&entries[*i].1.number),
            None => true,
        };
        let (mut own, others): (Vec<_>, Vec<_>) = lines
            .into_iter()
            .partition(|line| line.iter().any(waits_for));
        lines = others;
        let mut line: Vec<usize> = own.drain(..).flatten().collect();
        line.push(at);
        line.sort_unstable();
        lines.push(line);
    }
    lines.sort_unstable();
    lines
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
    for (at, (queued, m)) in entries.iter().enumerate() {
        let commit = queued.candidate.as_deref();
        let of = commit.and_then(|oid| statuses.get(oid));
        let of = of.map(Vec::as_slice).unwrap_or_default();
        let mut row = QueueRow::new((queued, m), of, &base);
        // A batch has one commit, whose checks stand at the last one shown.
        let in_batch = |(_, m): &&(Queued, About)| queued.batch.contains(&m.number);
        if let Some((_, last)) = entries[at + 1..].iter().rfind(in_batch) {
            row = row.tested_with(last.number);
        } else if let Some(commit) = commit {
            let is_shown = |n: &i32| entries.iter().any(|(_, m)| m.number == *n);
            let hidden = queued.batch.iter().filter(|n| !is_shown(n));
            row.together = numbers_words(&hidden.copied().map(i64::from).collect::<Vec<_>>(), 0);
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
    let ahead = own.ahead();
    // Empty if it's so far back that the queue's page doesn't show it.
    queue.entries.truncate(own.position);
    if let Some(lanes) = &own.lanes {
        let is_near = |number: i32| number == m.number || lanes.behind.contains(&number);
        queue.entries.retain(|(_, about)| is_near(about.number));
    }
    let from = ahead.saturating_sub(AHEAD);
    let near = queue.entries.get(from..).unwrap_or_default();
    let mut rows = rows(state, subject, a, near).await?;
    for row in &mut rows {
        row.current = row.number == m.number;
    }
    let mut own_row = rows.iter().filter(|row| row.current);
    Ok(Some(QueuePlace {
        headline: match &own.lanes {
            Some(lanes) if !lanes.all => {
                format!(
                    "{} in the merge queue, for {}",
                    nth(ahead + 1),
                    touches(&[&own])
                )
            }
            _ => format!("{} in the merge queue", nth(ahead + 1)),
        },
        // The first one leaves then.
        has_failed: ahead > 0 && own_row.any(|row| row.tone == "blocking"),
        waits: own.candidate.is_none() && own.entry.waits_for.is_some(),
        length: own.length,
        href: queue_href(&format!("/{ns}/{repo}"), branch),
        may_leave: services.may_leave_queue(subject, a, &own.entry),
        line: QueueLine {
            branch: own.entry.target_branch,
            touches: String::new(),
            hidden: from,
            rows,
        },
    }))
}

struct QueueLive {
    branch: String,
    /// Changes to different projects don't wait for each other.
    has_lanes: bool,
    /// The page's own address, to ask again.
    href: String,
    /// One, or with lanes one for each part that waits for nobody outside.
    lines: Vec<QueueLine>,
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

/// The rows of a queue in their lines.
fn drawn(queue: &Queue, rows: Vec<QueueRow>) -> Vec<QueueLine> {
    let lines = lines(&queue.entries);
    let has_more = lines.len() > 1;
    let mut rows: Vec<Option<QueueRow>> = rows.into_iter().map(Some).collect();
    let line = |places: Vec<usize>| {
        let entries: Vec<&Queued> = places.iter().map(|&i| &queue.entries[i].0).collect();
        QueueLine {
            branch: queue.branch.clone(),
            touches: if has_more {
                touches(&entries)
            } else {
                String::new()
            },
            hidden: 0,
            rows: places.iter().filter_map(|&i| rows[i].take()).collect(),
        }
    };
    lines.into_iter().map(line).collect()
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
        lines: drawn(&queue, rows(&state, &subject, &a, &queue.entries).await?),
        has_lanes: queue.entries.iter().any(|(q, _)| q.lanes.is_some()),
        branch: queue.branch,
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

    /// An entry with this number that is in the lanes of `projects`, all of
    /// them without any, and waits for `behind`.
    fn entry(number: i32, projects: &[&str], behind: &[i32]) -> (Queued, About) {
        use slath_service::merge_queue::InLanes;
        let entry = slath_db::merge_queue::Entry {
            mr_id: uuid::Uuid::nil(),
            repo_id: uuid::Uuid::nil(),
            target_branch: "main".to_owned(),
            place: number.into(),
            added_by: uuid::Uuid::nil(),
            added_at: time::OffsetDateTime::UNIX_EPOCH,
            head_oid: String::new(),
            strategy: "squash".to_owned(),
            commit_message: None,
            delete_source: None,
            upto_change: None,
            waits_for: None,
            refused_on: None,
            folders: None,
            plan: None,
            part: None,
        };
        let queued = Queued {
            entry,
            position: 1,
            length: 1,
            candidate: None,
            batch: Vec::new(),
            lanes: Some(InLanes {
                all: projects.is_empty(),
                projects: projects.iter().map(|&p| p.to_owned()).collect(),
                targets: 0,
                behind: behind.to_vec(),
            }),
        };
        let about = About {
            mr_id: uuid::Uuid::nil(),
            number,
            title: "Add it".to_owned(),
            origin: slath_core::origin::Origin::Member,
            author: None,
            added_by: "alice".to_owned(),
        };
        (queued, about)
    }

    #[test]
    fn conf_review_29_those_who_wait_for_each_other_are_one_line() {
        let entries = [
            entry(1, &["web"], &[]),
            entry(2, &["api"], &[]),
            entry(3, &["web"], &[1]),
            entry(4, &["docs"], &[]),
        ];
        assert_eq!(lines(&entries), [vec![0, 2], vec![1], vec![3]]);
        // One that waits for two lines makes them one.
        let mut joined = entries.to_vec();
        joined.push(entry(5, &["web", "api"], &[1, 2, 3]));
        assert_eq!(lines(&joined), [vec![0, 1, 2, 4], vec![3]]);
        // Without lanes everything is.
        for (queued, _) in &mut joined {
            queued.lanes = None;
        }
        assert_eq!(lines(&joined), [vec![0, 1, 2, 3, 4]]);
    }

    #[test]
    fn conf_review_29_a_line_is_named_after_its_projects() {
        let name = |entries: &[&[&str]]| {
            let entries: Vec<_> = entries.iter().map(|p| entry(1, p, &[])).collect();
            touches(&entries.iter().map(|(queued, _)| queued).collect::<Vec<_>>())
        };
        assert_eq!(name(&[&["web"], &["web"]]), "web");
        assert_eq!(name(&[&["web"], &["docs", "api"]]), "api, docs and web");
        assert_eq!(name(&[&["a", "b", "c", "d", "e"]]), "a, b, c and 2 more");
        assert_eq!(name(&[&["web"], &[]]), "All projects");
    }

    #[test]
    fn a_branch_name_is_escaped_in_the_address() {
        assert_eq!(
            queue_href("/a/b", "release/1&2"),
            "/a/b/merge-queue?branch=release%2F1%262"
        );
    }
}
