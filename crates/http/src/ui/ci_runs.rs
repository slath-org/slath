// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs: the list of a repository, and a run with its jobs. What isn't
//! over yet reloads itself in place. For a job, see `ci_jobs`.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::{Action, Subject, UserKind};
use slath_db::ci_attempts::AttemptInfo;
use slath_db::ci_runs::{JobInfo, RunInfo, TaskInfo};
use slath_db::statuses::NEEDS_TRUST;
use slath_service::Services;
use slath_service::ci_again::Again;
use slath_service::ci_run_access::{RUN_STATES, RunAt, RunDetails, RunQuery, task_id};
use slath_service::ci_times::{Left, Times};
use slath_service::ci_vouches::{NeedsTrust, WayToTrust};
use slath_service::repos::RepoAccess;
use time::OffsetDateTime;

use super::ci_artifacts::ArtifactRow;
use super::ci_graph::{Graph, graph};
use super::ci_left;
use super::ci_open_runs::{MOST, Running};
use super::repos::RepoHeader;
use super::{HxRequest, PageCtx, Time, Who, render, render_hx};
use crate::AppState;
use crate::api::ci_runs::{AttemptQuery, JobsAgain};
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// The area of the side menu.
pub(super) const TAB: &str = "runs";
const PER_PAGE: usize = 30;

/// A state as pages show it: never by its color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateView {
    pub tone: &'static str,
    pub icon: &'static str,
    pub word: &'static str,
}

pub(super) fn state_view(state: &str) -> StateView {
    let (tone, icon, word) = match state {
        "success" => ("done", "circle-check", "Succeeded"),
        "failure" => ("blocking", "circle-x", "Failed"),
        "error" => ("blocking", "triangle-alert", "Couldn’t run"),
        "ignored_failure" => ("unknown", "triangle-alert", "Failed, but doesn’t count"),
        "cancelled" => ("unknown", "x", "Cancelled"),
        "skipped" => ("unknown", "circle-dashed", "Skipped"),
        "running" => ("waiting", "activity", "Running"),
        "awaiting_approval" => ("waiting", "user-search", "Waiting for approval"),
        "queued" => ("waiting", "clock", "Waiting for a runner"),
        "blocked" => ("waiting", "clock", "Waiting for other jobs"),
        _ => ("waiting", "clock", "Waiting"),
    };
    StateView { tone, icon, word }
}

/// How long something took, or has been running so far. The page counts on
/// from there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Took {
    /// Empty if it hasn't started.
    pub text: String,
    /// The seconds, if it's still running.
    pub running: Option<i64>,
}

impl Took {
    pub fn new(
        (started, ended): (Option<OffsetDateTime>, Option<OffsetDateTime>),
        now: OffsetDateTime,
    ) -> Self {
        let so_far = |started: OffsetDateTime| (now - started).whole_seconds().max(0);
        Self {
            text: duration(started, ended.unwrap_or(now)),
            running: started.filter(|_| ended.is_none()).map(so_far),
        }
    }
}

/// In words; `web/src/elapsed.ts` has the same.
pub(super) fn duration(from: Option<OffsetDateTime>, to: OffsetDateTime) -> String {
    let Some(from) = from else {
        return String::new();
    };
    in_words(to - from)
}

pub(super) fn in_words(time: time::Duration) -> String {
    let seconds = time.whole_seconds().max(0);
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// When something ran, as a bar on the time of the whole; in percent.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Bar {
    pub tone: &'static str,
    /// Where it began to wait, if it did.
    pub wait: f64,
    pub start: f64,
    pub width: f64,
    /// How far it may still go on from there; 0 if that isn't known.
    pub left: f64,
    /// What it shows, in words.
    pub words: String,
}

impl Bar {
    /// With what's left until `end`, on the same whole.
    fn until(
        self,
        (whole_start, whole_end): (OffsetDateTime, OffsetDateTime),
        end: OffsetDateTime,
    ) -> Self {
        let to = part_of((whole_start, whole_end), end);
        Self {
            left: (to - self.start - self.width).max(0.0),
            ..self
        }
    }
}

/// Where a moment is in the whole, in percent.
pub(super) fn part_of((start, end): (OffsetDateTime, OffsetDateTime), at: OffsetDateTime) -> f64 {
    let whole = (end - start).as_seconds_f64().max(0.001);
    let part = (at - start).as_seconds_f64() / whole * 100.0;
    (part.clamp(0.0, 100.0) * 100.0).round() / 100.0
}

/// Which parts the bars of a run have, for the key above them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BarKey {
    has_waited: bool,
    has_run: bool,
    has_left: bool,
}

impl BarKey {
    /// `None` without bars.
    fn of(jobs: &[JobRow]) -> Option<Self> {
        let bars = || jobs.iter().filter_map(|job| job.bar.as_ref());
        bars().next()?;
        Some(Self {
            has_waited: bars().any(|bar| bar.wait < bar.start),
            has_run: bars().any(|bar| bar.width > 0.0),
            has_left: bars().any(|bar| bar.left > 0.0),
        })
    }
}

/// How long a job waited for a runner and ran, with what may be left.
fn job_words(
    (queued, started, ended): (
        OffsetDateTime,
        Option<OffsetDateTime>,
        Option<OffsetDateTime>,
    ),
    left: &str,
    now: OffsetDateTime,
) -> String {
    let waited = in_words(started.or(ended).unwrap_or(now) - queued);
    let ran = duration(started, ended.unwrap_or(now));
    match (started, ended) {
        (None, None) => format!("Has waited {waited} for a runner"),
        (None, Some(_)) => format!("Waited {waited} for a runner, never ran"),
        (Some(_), Some(_)) => format!("Waited {waited} for a runner, ran {ran}"),
        (Some(_), None) if left.is_empty() => {
            format!("Waited {waited} for a runner, running for {ran}")
        }
        (Some(_), None) => format!("Waited {waited} for a runner, running for {ran}, {left}"),
    }
}

/// A bar for what waited from the first time on and ran between the others.
pub(super) fn bar(
    whole: (OffsetDateTime, OffsetDateTime),
    (queued, started, ended): (OffsetDateTime, Option<OffsetDateTime>, OffsetDateTime),
    (tone, words): (&'static str, String),
) -> Bar {
    let at = |time| part_of(whole, time);
    let end = at(ended);
    let start = started.map_or(end, at);
    // What was short is still seen.
    let width = if started.is_some() {
        (end - start).max(0.5)
    } else {
        0.0
    };
    Bar {
        tone,
        wait: at(queued).min(start),
        start: start.min(100.0 - width),
        width,
        left: 0.0,
        words,
    }
}

pub(super) struct RunRow {
    /// Of its row, so that it stays the same one when the list changes.
    pub id: String,
    /// If the list has runs of several.
    pub repo: Option<String>,
    pub number: i32,
    pub attempt: i32,
    /// What its commit is about, if that's known.
    pub subject: Option<String>,
    pub name: String,
    pub state: StateView,
    /// `None` if nobody started it.
    pub actor: Option<Who>,
    pub event: &'static str,
    pub ref_name: String,
    commit: String,
    pub created: Time,
    pub took: Took,
}

fn event_words(event: &str) -> &'static str {
    match event {
        "push" => "Push",
        "pull_request" => "Merge request",
        "merge_group" => "Merge queue",
        "workflow_dispatch" => "Started by hand",
        "schedule" => "Schedule",
        _ => "Event",
    }
}

/// The short name of a branch or tag, or a merge request as `!7`.
fn short_ref(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let request = name.strip_prefix("refs/merge-requests/");
    if let Some((number, _)) = request.and_then(|rest| rest.split_once('/')) {
        return format!("!{number}");
    }
    let short = ["refs/heads/", "refs/tags/"]
        .iter()
        .find_map(|start| name.strip_prefix(start));
    short.unwrap_or(&name).to_owned()
}

impl RunRow {
    pub fn new(run: RunInfo, subjects: &HashMap<String, String>) -> Self {
        let now = OffsetDateTime::now_utc();
        Self {
            id: format!("run-{}", run.number),
            repo: None,
            number: run.number,
            attempt: run.attempt,
            state: state_view(&run.state),
            actor: match (run.event.as_str(), run.actor) {
                (_, Some(name)) => Some(Who::Account(name)),
                ("schedule", None) => None,
                (_, None) => Some(Who::Deleted),
            },
            event: event_words(&run.event),
            ref_name: short_ref(&run.ref_name),
            subject: subjects
                .get(&run.commit_oid)
                .filter(|s| !s.is_empty())
                .cloned(),
            commit: run.commit_oid,
            created: run.created_at.into(),
            took: Took::new((run.started_at, run.finished_at), now),
            name: run.workflow_name,
        }
    }

    /// In a list with runs of several repositories.
    pub fn of_repo(&mut self, repo: String) {
        self.id = format!("run-{repo}-{}", self.number);
        self.repo = Some(repo);
    }
}

struct RunsView {
    base: String,
    /// The first page of all runs, which starts with those that go on.
    is_first: bool,
    running: Running,
    runs: Vec<RunRow>,
    /// What to say if there are none.
    empty: &'static str,
}

/// What of the list changes while runs go on.
#[derive(Template)]
#[template(path = "repo/runs_live.html")]
struct RunsLive<'a> {
    ctx: &'a PageCtx,
    live: &'a RunsView,
}

#[derive(Template)]
#[template(path = "repo/runs.html")]
struct RunsPage {
    ctx: PageCtx,
    header: RepoHeader,
    live: RunsView,
    can_dispatch: bool,
    /// The chosen state, or empty for all.
    state: String,
    /// The states to choose from, with their words.
    states: Vec<(&'static str, &'static str)>,
    next: Option<String>,
}

impl RunsPage {
    /// The word for the chosen state.
    fn state_word(&self) -> &'static str {
        let found = self.states.iter().find(|(name, _)| *name == self.state);
        found.map_or("All", |(_, word)| word)
    }
}

#[derive(Deserialize, Default)]
struct RunsQuery {
    #[serde(default)]
    state: String,
    page: Option<usize>,
}

async fn runs(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<RunsQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let a = services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    // An unknown state is none, as in the other lists.
    let chosen = RUN_STATES.into_iter().find(|state| *state == q.state);
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let query = RunQuery {
        state: chosen.map(str::to_owned),
        is_over: chosen.is_none().then_some(true),
        ..RunQuery::default()
    };
    let part = ((page - 1) * PER_PAGE, PER_PAGE);
    let (runs, more) = services
        .ci_runs(&subject, (&ns, &repo), &query, part)
        .await?;
    let is_first = chosen.is_none() && page == 1;
    let open = match is_first {
        true => services.open_ci_runs(&subject, &a, MOST).await?,
        false => (Vec::new(), false),
    };
    let all: Vec<_> = open.0.iter().map(|open| &open.run).chain(&runs).collect();
    let subjects = services.run_subjects(&all).await;
    let rows = runs.into_iter().map(|run| RunRow::new(run, &subjects));
    let live = RunsView {
        base: format!("/{}/{}/runs", a.repo.namespace, a.repo.name),
        is_first,
        running: Running::new(&a.repo.namespace, open, &subjects),
        runs: rows.collect(),
        empty: match chosen {
            Some(_) => "No runs in this state.",
            None => "No runs yet.",
        },
    };
    if hx.partial {
        let live = RunsLive {
            ctx: &ctx,
            live: &live,
        };
        return Ok(render_hx(hx, &live, &live));
    }
    let chosen = chosen.unwrap_or_default();
    Ok(render(&RunsPage {
        header: RepoHeader::load(&state, &a, &subject, TAB).await,
        live,
        can_dispatch: services.may_dispatch(&a, &subject),
        next: more.then(|| format!("?state={chosen}&page={}", page + 1)),
        states: RUN_STATES
            .map(|state| (state, state_view(state).word))
            .into(),
        state: chosen.to_owned(),
        ctx,
    }))
}

/// Where the pages of a run are, and those of one of its attempts.
#[derive(Debug, Clone)]
pub(super) struct RunLinks {
    pub run: String,
    /// `?attempt=1` for an earlier attempt; empty for the newest one.
    pub query: String,
}

impl RunLinks {
    pub fn new(a: &RepoAccess, at: RunAt) -> Self {
        Self {
            run: format!("/{}/{}/runs/{}", a.repo.namespace, a.repo.name, at.number),
            query: at
                .attempt
                .map(|n| format!("?attempt={n}"))
                .unwrap_or_default(),
        }
    }

    pub fn job(&self, id: &str) -> String {
        format!("{}/jobs/{id}{}", self.run, self.query)
    }
}

struct AttemptTab {
    number: i32,
    href: String,
    state: StateView,
    is_shown: bool,
}

struct AgainView {
    by: Who,
    at: Time,
    /// Only those that hadn't passed.
    is_failed_only: bool,
}

struct JobRow {
    /// Where the diagram leads if the job has a matrix.
    id: Option<String>,
    name: String,
    /// Its page; a job that hasn't been given to runners has none.
    href: Option<String>,
    state: StateView,
    /// Why it's in this state, if that isn't clear.
    reason: String,
    took: Took,
    /// How long it may still run, if that's known.
    left: String,
    bar: Option<Bar>,
}

/// What of a run changes while it goes on.
#[derive(Template)]
#[template(path = "repo/run_live.html")]
struct RunLive<'a> {
    ctx: &'a PageCtx,
    run: &'a RunView,
}

struct RunView {
    links: RunLinks,
    row: RunRow,
    /// More than one, or none.
    attempts: Vec<AttemptTab>,
    /// Who started the one that's shown, unless it's the first.
    again: Option<AgainView>,
    /// How it can run again, the best way first.
    ways: &'static [Again],
    /// How long it may still run, if that's known.
    left: String,
    artifacts: Vec<ArtifactRow>,
    can_delete: bool,
    graph: Option<Graph>,
    jobs: Vec<JobRow>,
    key: Option<BarKey>,
    is_over: bool,
    error: Option<String>,
    /// Someone asked it to stop, and it hasn't yet.
    is_stopping: bool,
    can_cancel: bool,
    can_approve: bool,
    /// The secrets that code of a bot reads, if that's why it waits.
    withheld: Vec<String>,
    /// It only gets runners for one job,
    is_isolated: bool,
    /// and some of its jobs wait for one, so someone may let it use others.
    can_free: bool,
    approved: Option<(Option<Who>, Time)>,
    /// Jobs that wait for somebody to vouch for the code, and the page of
    /// the merge request.
    needs_trust: Option<(NeedsTrust, String)>,
    /// The run with the change, if this is one without it, or the other way
    /// round: which one it is, its number, and its page.
    counterpart: Option<(&'static str, i32, String)>,
}

#[derive(Template)]
#[template(path = "repo/run.html")]
struct RunPage {
    ctx: PageCtx,
    header: RepoHeader,
    run: RunView,
    path: String,
    /// What it was given, if someone started it by hand.
    inputs: Vec<(String, String)>,
}

/// The jobs of a run on its time: one row for each that runners get, and
/// one for each that isn't so far. The time goes to the end that's expected,
/// so the bars don't shrink while the run goes on. Jobs that an earlier
/// attempt ran aren't on the time of this one, which began at `begun`.
fn job_rows(
    jobs: Vec<(JobInfo, Vec<TaskInfo>)>,
    (run, times, left): (&RunInfo, &Times, Option<Left>),
    (links, begun, now): (&RunLinks, OffsetDateTime, OffsetDateTime),
) -> Vec<JobRow> {
    let until = |left: Left| now + time::Duration::seconds(ci_left::end(left));
    let tasks = jobs.iter().flat_map(|(_, tasks)| tasks);
    let ends = tasks.filter_map(|task| Some(until(times.of_job(task, now)?.left)));
    let expected = ends.chain(left.map(until)).max().unwrap_or(now);
    let whole = (begun, run.finished_at.unwrap_or(expected));
    let mut rows = Vec::new();
    for (job, tasks) in jobs {
        if tasks.is_empty() {
            let state = job.outcome.as_deref().unwrap_or("blocked");
            let needs = if job.needs.is_empty() || job.outcome.is_some() {
                String::new()
            } else {
                format!("Needs {}", job.needs.join(", "))
            };
            rows.push(JobRow {
                id: Some(format!("job-{}", job.key)),
                name: job.key,
                href: None,
                state: state_view(state),
                reason: job.error.unwrap_or(needs),
                took: Took::default(),
                left: String::new(),
                bar: None,
            });
            continue;
        }
        for (number, task) in tasks.into_iter().enumerate() {
            let state = state_view(&task.state);
            let end = task.finished_at.unwrap_or(now);
            let expected = times.of_job(&task, now);
            let left = expected.map(ci_left::of_job).unwrap_or_default();
            let is_new = task.run_attempt == run.attempt;
            let moments = (task.queued_at, task.started_at, task.finished_at);
            let seen = (state.tone, job_words(moments, &left, now));
            let bar = bar(whole, (task.queued_at, task.started_at, end), seen);
            rows.push(JobRow {
                id: (number == 0).then(|| format!("job-{}", job.key)),
                href: Some(links.job(&task_id(&task))),
                state,
                took: Took::new((task.started_at, task.finished_at), now),
                left,
                bar: is_new.then(|| match expected {
                    Some(job) => bar.until(whole, until(job.left)),
                    None => bar,
                }),
                reason: match task.message {
                    Some(why) => why,
                    None if task.needs_trust => NEEDS_TRUST.to_owned(),
                    None if is_new => String::new(),
                    None => format!("From attempt {}", task.run_attempt),
                },
                name: task.name,
            });
        }
    }
    rows
}

fn run_view(
    services: &Services,
    (a, subject): (&RepoAccess, &Subject),
    (details, needs_trust): (RunDetails, Option<NeedsTrust>),
    subjects: &HashMap<String, String>,
) -> RunView {
    let now = OffsetDateTime::now_utc();
    let left = details.times.of_run(&details, now);
    let ways = services.ways_to_rerun((a, subject), &details);
    let RunDetails {
        run,
        attempts,
        jobs,
        artifacts,
        times,
        ..
    } = details;
    let newest = attempts.last().map_or(run.attempt, |last| last.attempt);
    let links = |attempt: i32| {
        let attempt = (attempt != newest).then_some(attempt);
        RunLinks::new(
            a,
            RunAt {
                number: run.number,
                attempt,
            },
        )
    };
    let tab = |then: &AttemptInfo| {
        let RunLinks { run: href, query } = links(then.attempt);
        AttemptTab {
            number: then.attempt,
            href: href + &query,
            state: state_view(&then.state),
            is_shown: then.attempt == run.attempt,
        }
    };
    let tabs: Vec<AttemptTab> = attempts.iter().map(tab).collect();
    let links = links(run.attempt);
    let shown = attempts
        .into_iter()
        .find(|then| then.attempt == run.attempt);
    let begun = shown
        .as_ref()
        .map_or(run.created_at, |then| then.created_at);
    let is_over = run.finished_at.is_some();
    let is_person = matches!(
        subject,
        Subject::User {
            kind: UserKind::Human,
            ..
        }
    );
    let may_approve = is_person && a.can(subject, Action::CiApproveExternalRun);
    let mut tasks = jobs.iter().flat_map(|(_, tasks)| tasks);
    let has_waiting = tasks.any(|task| task.state == "queued");
    let artifacts = artifacts.into_iter();
    let graph = graph(&jobs, &links);
    let jobs = job_rows(jobs, (&run, &times, left), (&links, begun, now));
    RunView {
        artifacts: artifacts
            .map(|kept| ArtifactRow::new(kept, &links))
            .collect(),
        can_delete: a.can(subject, Action::CiCancel),
        graph,
        key: BarKey::of(&jobs),
        jobs,
        left: left.map(ci_left::of_run).unwrap_or_default(),
        is_over,
        error: run.error.clone(),
        is_stopping: !is_over && run.cancel_requested_at.is_some(),
        can_cancel: !is_over
            && run.cancel_requested_at.is_none()
            && a.can(subject, Action::CiCancel),
        can_approve: run.state == "awaiting_approval" && may_approve,
        withheld: run.withheld_secrets.clone(),
        needs_trust: needs_trust.map(|needs| {
            let (repo, number) = (&a.repo, needs.mr);
            let page = format!("/{}/{}/merge-requests/{number}", repo.namespace, repo.name);
            (needs, page)
        }),
        counterpart: match (run.with_change, run.without_change) {
            (Some(number), _) => Some(("With", number)),
            (None, number) => number.map(|number| ("Without", number)),
        }
        .map(|(which, number)| (which, number, RunLinks::new(a, number.into()).run)),
        is_isolated: run.is_isolated,
        can_free: run.is_isolated && has_waiting && may_approve,
        // Another attempt may have been trusted.
        approved: run
            .approved_at
            .filter(|_| run.trust == "external")
            .map(|at| {
                let by = run.approved_by.clone().map(Who::Account);
                (by, at.into())
            }),
        attempts: if tabs.len() > 1 { tabs } else { Vec::new() },
        again: shown.filter(|then| then.attempt > 1).map(|then| AgainView {
            by: then.started_by.map_or(Who::Deleted, Who::Account),
            at: then.created_at.into(),
            is_failed_only: then.jobs.as_deref() == Some("failed"),
        }),
        ways,
        row: RunRow::new(run, subjects),
        links,
    }
}

async fn run(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<AttemptQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let a = services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let details = services
        .ci_run(&subject, (&ns, &repo), q.of(number))
        .await?;
    let path = details.run.workflow_path.clone();
    let inputs = details.inputs.clone().unwrap_or_default().into_iter();
    let inputs = inputs.map(|(name, value)| (name, shown_value(&value)));
    // The part that changes doesn't show the commit.
    let subjects = match hx.partial {
        true => HashMap::new(),
        false => services.run_subjects(&[&details.run]).await,
    };
    let needs_trust = services.needs_trust((&a, &subject), &details).await?;
    let details = (details, needs_trust);
    let run = run_view(services, (&a, &subject), details, &subjects);
    if hx.partial {
        let live = RunLive {
            ctx: &ctx,
            run: &run,
        };
        return Ok(render_hx(hx, &live, &live));
    }
    Ok(render(&RunPage {
        header: RepoHeader::load(&state, &a, &subject, TAB).await,
        run,
        path,
        inputs: inputs.collect(),
        ctx,
    }))
}

/// A value on one line; the API has all of a long one.
fn shown_value(value: &str) -> String {
    const MOST: usize = 200;
    let mut shown: String = value.chars().take(MOST).collect();
    if value.chars().nth(MOST).is_some() {
        shown.push('…');
    }
    slath_markup::reveal_hidden(&shown).into_owned()
}

/// A form without fields of its own.
#[derive(Deserialize)]
struct Pressed {}

async fn cancel(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Form(Pressed {}): Form<Pressed>,
) -> Result<Response, AppError> {
    let services = &state.services;
    services
        .cancel_ci_run(&s.subject, (&ns, &repo), number)
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}")).into_response())
}

async fn approve(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Form(Pressed {}): Form<Pressed>,
) -> Result<Response, AppError> {
    let services = &state.services;
    services
        .approve_ci_run(&s.subject, (&ns, &repo), number)
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}")).into_response())
}

/// What the page has shown of the merge request.
#[derive(Deserialize)]
struct TrustForm {
    merge_request: i32,
    head: String,
}

async fn trust(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Form(form): Form<TrustForm>,
) -> Result<Response, AppError> {
    let of = (ns.as_str(), repo.as_str(), form.merge_request);
    let services = &state.services;
    services.run_trusted(&s.subject, of, &form.head).await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}")).into_response())
}

#[derive(Deserialize)]
struct RerunForm {
    jobs: JobsAgain,
}

async fn rerun(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Form(form): Form<RerunForm>,
) -> Result<Response, AppError> {
    let services = &state.services;
    services
        .rerun_ci_run(&s.subject, (&ns, &repo), (number, form.jobs.into()))
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/runs/{number}")).into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as("/{ns}/{repo}/runs", Access::Resource, get(runs))
        .route_as("/{ns}/{repo}/runs/{number}", Access::Resource, get(run))
        .route_as(
            "/{ns}/{repo}/runs/{number}/cancel",
            Access::Resource,
            post(cancel),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/approve",
            Access::Resource,
            post(approve),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/trust",
            Access::Resource,
            post(trust),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/rerun",
            Access::Resource,
            post(rerun),
        )
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn bars_stand_on_the_time_of_the_whole() {
        let at = |second: i64| datetime!(2026-12-26 10:00 UTC) + time::Duration::seconds(second);
        let whole = (at(0), at(100));
        let seen = |queued, started: Option<i64>, ended| {
            let seen = ("done", String::new());
            let bar = bar(whole, (at(queued), started.map(at), at(ended)), seen);
            (bar.wait, bar.start, bar.width)
        };
        assert_eq!(seen(10, Some(20), 50), (10.0, 20.0, 30.0));
        // One that only waits has no part that ran.
        assert_eq!(seen(10, None, 100), (10.0, 100.0, 0.0));
        // Too short to be seen, also at the end.
        assert_eq!(seen(0, Some(0), 0), (0.0, 0.0, 0.5));
        assert_eq!(seen(0, Some(100), 100), (0.0, 99.5, 0.5));
        // What's left goes on where it is now, and not past the whole.
        let left = |to| {
            let seen = ("waiting", String::new());
            let now = bar(whole, (at(0), Some(at(10)), at(40)), seen);
            now.until(whole, at(to)).left
        };
        assert_eq!(
            [left(75), left(40), left(20), left(500)],
            [35.0, 0.0, 0.0, 60.0]
        );
        // A whole without a length doesn't divide by zero.
        let seen = ("done", String::new());
        let none = bar((at(0), at(0)), (at(0), Some(at(0)), at(0)), seen);
        assert!(none.start.is_finite() && none.width.is_finite());
    }

    #[test]
    fn a_bar_says_what_it_shows() {
        let at = |second: i64| datetime!(2026-12-26 10:00 UTC) + time::Duration::seconds(second);
        let seen = |started: Option<i64>, ended: Option<i64>, left| {
            job_words((at(0), started.map(at), ended.map(at)), left, at(100))
        };
        assert_eq!(seen(None, None, ""), "Has waited 1 min 40 s for a runner");
        assert_eq!(
            seen(None, Some(9), ""),
            "Waited 9 s for a runner, never ran"
        );
        assert_eq!(
            seen(Some(5), Some(20), ""),
            "Waited 5 s for a runner, ran 15 s"
        );
        let running = "Waited 1 min 0 s for a runner, running for 40 s";
        assert_eq!(seen(Some(60), None, ""), running);
        assert_eq!(
            seen(Some(60), None, "about 20 s left"),
            format!("{running}, about 20 s left")
        );
    }

    #[test]
    fn durations_are_short() {
        let end = datetime!(2026-12-26 10:00 UTC);
        let seen = |seconds| duration(Some(end - time::Duration::seconds(seconds)), end);
        assert_eq!(seen(0), "0 s");
        assert_eq!(seen(61), "1 min 1 s");
        assert_eq!(seen(3 * 3600 + 125), "3 h 2 min");
        assert_eq!(seen(-5), "0 s");
        assert_eq!(duration(None, end), "");
        let start = end - time::Duration::seconds(61);
        let seen = |started, ended| {
            let took = Took::new((started, ended), end);
            (took.text, took.running)
        };
        assert_eq!(seen(Some(start), None), ("1 min 1 s".to_owned(), Some(61)));
        assert_eq!(seen(Some(start), Some(end)), ("1 min 1 s".to_owned(), None));
        assert_eq!(seen(None, None), (String::new(), None));
    }

    #[test]
    fn refs_have_short_names() {
        for (name, short) in [
            ("refs/heads/a/b", "a/b"),
            ("refs/tags/v1", "v1"),
            ("refs/merge-requests/7/head", "!7"),
            ("refs/other", "refs/other"),
        ] {
            assert_eq!(short_ref(name.as_bytes()), short);
        }
    }
}
