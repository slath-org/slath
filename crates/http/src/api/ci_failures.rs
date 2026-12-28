// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/commits/{oid}/failed-jobs`: why jobs of Slath's own
//! CI failed on a commit.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use serde::Serialize;
use slath_service::ci_failures::Failure;
use utoipa::ToSchema;

use super::request::Query;
use super::support::{PageParams, page_of};
use super::{ApiSubject, TextOrigin};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A failed job of Slath's own CI, or a run that couldn't start one.
#[derive(Serialize, ToSchema)]
pub struct CiFailedJob {
    /// Always `true`: names and the log come from the code that ran.
    pub untrusted_content: bool,
    /// Always `code`.
    pub origin: TextOrigin,
    /// The number of its run.
    pub run: i32,
    /// Its `id` in the run; `null` if the workflow or a job couldn't start.
    pub job: Option<String>,
    /// The context of its status.
    pub context: String,
    /// `failure`, or `error` if it couldn't run to its end.
    pub state: String,
    /// Why it ended as it did, if no step says it.
    pub message: Option<String>,
    /// The first step that failed; `null` if none did, as when the runner
    /// was lost.
    pub step: Option<CiFailedStep>,
    /// `null` without a job.
    pub log: Option<CiLogEnd>,
}

#[derive(Serialize, ToSchema)]
pub struct CiFailedStep {
    /// From 1.
    pub number: u32,
    /// Its name in the workflow file, or what it runs.
    pub name: String,
    /// `null` if its program didn't fail with one: it couldn't start, or a
    /// signal or a timeout ended it.
    pub exit_code: Option<i32>,
}

/// The end of a log.
#[derive(Serialize, ToSchema)]
pub struct CiLogEnd {
    /// The last lines of the failed step, or of the job without one, as
    /// plain text: at most `limits.failure_log_lines` (100) and
    /// `limits.failure_log_bytes` (8 KiB).
    pub text: String,
    /// How many lines before them were left out.
    pub lines_left_out: u64,
    /// The API path that returns all of them.
    pub next: String,
}

#[derive(Serialize, ToSchema)]
pub struct CiFailedJobPage {
    pub items: Vec<CiFailedJob>,
    pub next_cursor: Option<String>,
}

impl CiFailedJob {
    /// `repo` is the API path of its repository.
    pub fn new(repo: &str, failure: Failure) -> Self {
        let step = failure.step.map(|step| CiFailedStep {
            number: step.index.saturating_add(1),
            name: step.name,
            exit_code: step.exit_code,
        });
        let run = failure.run.number;
        let log = failure.run.job.as_ref().map(|job| {
            let next = format!("{repo}/runs/{run}/jobs/{job}/log.txt");
            CiLogEnd {
                text: failure.log.text,
                lines_left_out: failure.log.left_out,
                next: match &step {
                    Some(step) => format!("{next}?step={}", step.number),
                    None => next,
                },
            }
        });
        Self {
            untrusted_content: true,
            origin: TextOrigin::Code,
            run,
            job: failure.run.job,
            context: failure.context,
            state: failure.state,
            message: failure.message,
            step,
            log,
        }
    }
}

/// Why jobs of Slath's own CI failed on a commit: those whose latest status
/// is `failure` or `error`, each with the step that failed and the end of
/// its log.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits/{oid}/failed-jobs", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path), PageParams),
    responses((status = 200, body = CiFailedJobPage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_failed_jobs(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, oid)): Path<(String, String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let (found, more) = state
        .services
        .ci_failures(&s, (&ns, &repo), &oid, (offset, limit))
        .await?;
    let base = format!("/api/v1/repos/{ns}/{repo}");
    let jobs = found.into_iter().map(|job| CiFailedJob::new(&base, job));
    let jobs: Vec<CiFailedJob> = jobs.collect();
    Ok(page_of(&state, &uri, jobs, offset, limit, more))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/commits/{oid}/failed-jobs",
        Access::Resource,
        axum::routing::get(list_failed_jobs),
    )
}
