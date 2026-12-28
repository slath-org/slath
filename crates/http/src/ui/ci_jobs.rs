// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A job of a CI run: its steps, and beside them what they printed. While it
//! runs, the steps reload in place, and the log asks for its new lines.

use askama::Template;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use slath_core::authz::Action;
use slath_db::ci_runs::TaskInfo;
use slath_service::ci_logs::{LogLines, LogQuery};
use slath_service::ci_run_access::{RunAt, StepInfo, steps_of, task_id};
use slath_service::ci_times::Expected;
use time::OffsetDateTime;

use super::ci_left;
use super::ci_runs::{Bar, RunLinks, StateView, TAB, Took, bar, in_words, state_view};
use super::repos::RepoHeader;
use super::{HxRequest, MarkupHtml, PageCtx, render, render_hx};
use crate::AppState;
use crate::api::ci_logs::{CiLogQuery, get_job_log};
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// How many lines of a log a page shows; the rest is in the plain text.
const LOG_LINES: u64 = 1000;

struct StepRow {
    /// From 1.
    number: usize,
    name: String,
    state: StateView,
    took: Took,
    bar: Option<Bar>,
    is_shown: bool,
}

struct LineView {
    number: u64,
    /// The step that begins with this line.
    heading: Option<String>,
    kind: &'static str,
    html: MarkupHtml,
}

/// The lines of a log, and where to get those that come later.
#[derive(Template)]
#[template(path = "repo/run_log.html")]
struct LogView<'a> {
    ctx: &'a PageCtx,
    lines: Vec<LineView>,
    /// Asks for what comes after these lines, while the job runs.
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "repo/run_job_live.html")]
struct JobLive<'a> {
    ctx: &'a PageCtx,
    job: &'a JobView,
}

struct JobView {
    href: String,
    /// `&attempt=1` for an earlier attempt; empty for the newest one.
    of: String,
    state: StateView,
    message: Option<String>,
    took: Took,
    /// How long it may still run, if that's known.
    left: String,
    steps: Vec<StepRow>,
    is_over: bool,
    /// The whole log is shown, not one step.
    is_whole: bool,
}

impl JobView {
    /// What's shown of the log, as in the address: a step's number, or `all`.
    fn choice(&self) -> String {
        let shown = self.steps.iter().filter(|s| s.is_shown && !self.is_whole);
        let mut numbers = shown.map(|s| s.number.to_string());
        numbers.next().unwrap_or_else(|| "all".to_owned())
    }
}

#[derive(Template)]
#[template(path = "repo/run_job.html")]
struct JobPage {
    ctx: PageCtx,
    header: RepoHeader,
    name: String,
    run_name: String,
    run_number: i32,
    run_href: String,
    /// The one that ran it, if there are several.
    attempt: Option<i32>,
    job: JobView,
    /// The rendered lines.
    log: MarkupHtml,
    is_empty: bool,
    left_out: u64,
    text_href: String,
}

#[derive(Deserialize, Default)]
struct JobQuery {
    /// The step to show, by its number, or `all`.
    #[serde(default)]
    step: String,
    /// Only the lines after this one, as rows for the log.
    after: Option<u64>,
    /// An earlier attempt of the run; without it, the newest one.
    attempt: Option<i32>,
}

/// Which step to show, from 0. Without a choice it's the one that failed.
fn shown_step(chosen: &str, steps: &[StepInfo]) -> Option<usize> {
    if chosen.is_empty() {
        return steps.iter().position(|step| step.state == "failure");
    }
    let number: usize = chosen.parse().ok()?;
    number.checked_sub(1).filter(|step| *step < steps.len())
}

/// What a line that begins with `##[…]` is, and its text.
fn kind_of(line: &str) -> (&'static str, &str) {
    let found = line
        .strip_prefix("##[")
        .and_then(|rest| rest.split_once(']'));
    match found {
        Some(("group", title)) => ("group", title),
        Some(("endgroup", _)) => ("end", ""),
        Some(("error", text)) => ("error", text),
        Some(("warning", text)) => ("warning", text),
        Some(("notice", text)) => ("notice", text),
        Some(("debug", text)) => ("debug", text),
        _ => ("", line),
    }
}

fn line_views(log: &LogLines, steps: &[StepInfo], with_headings: bool) -> Vec<LineView> {
    let mut before = None;
    let lines = log.lines.iter().filter_map(|line| {
        let is_new = with_headings && line.step != before && line.step.is_some();
        before = line.step.or(before);
        let step = line.step.and_then(|step| steps.get(step as usize));
        let (kind, text) = kind_of(&line.text);
        (kind != "end").then(|| LineView {
            number: line.number,
            heading: step.filter(|_| is_new).map(|step| step.name.clone()),
            kind,
            html: MarkupHtml::from_markup(slath_markup::ansi::line_html(text)),
        })
    });
    lines.collect()
}

async fn job(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path((ns, repo, number, id)): Path<(String, String, i32, String)>,
    Query(q): Query<JobQuery>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let services = &state.services;
    let a = services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let at = RunAt {
        number,
        attempt: q.attempt,
    };
    let details = services.ci_run(&subject, (&ns, &repo), at).await?;
    let times = details.times.clone();
    let mut tasks = details.jobs.into_iter().flat_map(|(_, tasks)| tasks);
    let task = tasks.find(|task| task_id(task) == id);
    let task = task.ok_or_else(AppError::not_found)?;
    let steps = steps_of(&task);
    let shown = shown_step(&q.step, &steps);
    let links = RunLinks::new(&a, at);
    let href = format!("{}/jobs/{id}", links.run);
    let of = q
        .attempt
        .map(|n| format!("&attempt={n}"))
        .unwrap_or_default();
    let is_over = task.finished_at.is_some();
    let now = OffsetDateTime::now_utc();
    let expected = times.of_job(&task, now);

    if hx.partial && q.after.is_none() {
        let job = job_view((&task, expected), &steps, shown, (href, of), now);
        let live = JobLive {
            ctx: &ctx,
            job: &job,
        };
        return Ok(render_hx(hx, &live, &live));
    }

    let query = LogQuery {
        step: shown.and_then(|step| u32::try_from(step).ok()),
        tail: Some(LOG_LINES),
        after: q.after,
    };
    let log = services
        .ci_log_lines(&subject, (&ns, &repo), (at, &id), query)
        .await?;
    let last = log.lines.last().map_or(q.after.unwrap_or(0), |l| l.number);
    let choice = shown.map_or("all".to_owned(), |step| (step + 1).to_string());
    let part = LogView {
        ctx: &ctx,
        // Those that come later continue a step that has its heading.
        lines: line_views(&log, &steps, shown.is_none() && q.after.is_none()),
        more: (!is_over).then(|| format!("{href}?step={choice}&after={last}{of}")),
    };
    if hx.partial {
        return Ok(render_hx(hx, &part, &part));
    }
    let rows = part.render().map_err(|e| AppError::internal(&e))?;
    let text_href = match shown {
        Some(step) => format!("{href}/log.txt?step={}{of}", step + 1),
        None => format!("{href}/log.txt{}", links.query),
    };
    Ok(render(&JobPage {
        header: RepoHeader::load(&state, &a, &subject, TAB).await,
        name: task.name.clone(),
        run_name: details.run.workflow_name,
        run_number: number,
        run_href: links.run + &links.query,
        attempt: (details.attempts.len() > 1).then_some(task.run_attempt),
        is_empty: log.lines.is_empty(),
        left_out: log.left_out,
        // It was escaped by its template.
        log: MarkupHtml::from_markup(rows),
        job: job_view((&task, expected), &steps, shown, (href, of), now),
        text_href,
        ctx,
    }))
}

fn job_view(
    (task, expected): (&TaskInfo, Option<Expected>),
    steps: &[StepInfo],
    shown: Option<usize>,
    (href, of): (String, String),
    now: OffsetDateTime,
) -> JobView {
    // To the end that's expected, so the bars don't shrink meanwhile.
    let left = expected.map_or(0, |job| ci_left::end(job.left));
    let end = task
        .finished_at
        .unwrap_or(now + time::Duration::seconds(left));
    let whole = (task.started_at.unwrap_or(end), end);
    let row = |(index, step): (usize, &StepInfo)| {
        let state = state_view(step.state);
        let end = step.finished_at.unwrap_or(now);
        // A runner also says when it skipped a step.
        let started = step.started_at.filter(|_| step.state != "skipped");
        StepRow {
            number: index + 1,
            name: step.name.clone(),
            state,
            took: Took::new((started, step.finished_at), now),
            bar: started.map(|start| {
                let after = in_words(start - whole.0);
                let ran = match step.finished_at {
                    Some(_) => "ran",
                    None => "running for",
                };
                let words = format!("Started after {after}, {ran} {}", in_words(end - start));
                bar(whole, (start, Some(start), end), (state.tone, words))
            }),
            is_shown: shown == Some(index),
        }
    };
    JobView {
        href,
        of,
        state: state_view(&task.state),
        message: task.message.clone(),
        took: Took::new((task.started_at, task.finished_at), now),
        left: expected.map(ci_left::of_job).unwrap_or_default(),
        steps: steps.iter().enumerate().map(row).collect(),
        is_over: task.finished_at.is_some(),
        is_whole: shown.is_none(),
    }
}

/// The plain text of a log, for a browser that's signed in.
async fn log_text(
    state: State<AppState>,
    session: MaybeSession,
    path: Path<(String, String, i32, String)>,
    query: crate::api::request::Query<CiLogQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let subject = crate::api::ApiSubject(session.subject());
    get_job_log(state, subject, path, query, headers).await
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/{ns}/{repo}/runs/{number}/jobs/{job}",
            Access::Resource,
            get(job),
        )
        .route_as(
            "/{ns}/{repo}/runs/{number}/jobs/{job}/log.txt",
            Access::Resource,
            get(log_text),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_failed_step_is_shown_first() {
        let step = |state| StepInfo {
            name: "a".to_owned(),
            state,
            started_at: None,
            finished_at: None,
            exit_code: None,
        };
        let steps = [step("success"), step("failure"), step("skipped")];
        assert_eq!(shown_step("", &steps), Some(1));
        assert_eq!(shown_step("", &steps[..1]), None);
        assert_eq!(shown_step("3", &steps), Some(2));
        for all in ["all", "0", "4", "-1"] {
            assert_eq!(shown_step(all, &steps), None, "{all}");
        }
    }
}
