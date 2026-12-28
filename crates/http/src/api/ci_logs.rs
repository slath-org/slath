// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `…/runs/{number}/jobs/{job}/log.txt`: what a CI job has printed.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use slath_service::ci_logs::LogQuery;
use slath_service::ci_run_access::RunAt;
use utoipa::IntoParams;

use super::ApiSubject;
use super::request::Query;
use crate::AppState;
use crate::error::{AppError, FieldError};
use crate::ranges::Served;
use crate::routes::{Access, RouteExt};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CiLogQuery {
    /// Only what this step has printed, by its number in the run.
    #[param(minimum = 1)]
    pub step: Option<u32>,
    /// Only the last lines, at most so many.
    pub tail: Option<u64>,
    /// Of an earlier attempt of the run; without it, of the newest one.
    #[param(minimum = 1)]
    pub attempt: Option<i32>,
}

/// The log of a CI job, as plain text. With `step` and `tail` it's only a
/// part, such as the last lines of the step that failed. While the job
/// runs, the log grows: `Range: bytes=<size so far>-` gets what's new, or
/// `416` if there's nothing.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/jobs/{job}/log.txt", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("job" = String, Path, description = "The `id` of a task in the run, such as `build`, or `test.2` with a matrix."), CiLogQuery),
    responses((status = 200, content_type = "text/plain", body = String), (status = 206, content_type = "text/plain", body = String), (status = 404, body = super::Problem), (status = 416, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn get_job_log(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number, job)): Path<(String, String, i32, String)>,
    Query(q): Query<CiLogQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if q.step == Some(0) {
        return Err(AppError::validation(vec![FieldError {
            field: "step".to_owned(),
            code: "invalid".to_owned(),
            message: "The first step has the number 1.".to_owned(),
        }]));
    }
    let query = LogQuery {
        step: q.step.map(|step| step - 1),
        tail: q.tail,
        after: None,
    };
    let services = &state.services;
    let run = RunAt {
        number,
        attempt: q.attempt,
    };
    let log = services
        .ci_log(&s, (&ns, &repo), (run, &job), query)
        .await?;
    let log = Served {
        file: log.file,
        bytes: log.bytes,
        content_type: "text/plain; charset=utf-8",
        download: None,
        visibility: log.visibility,
        digest: None,
    };
    log.respond(&headers).await
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/runs/{number}/jobs/{job}/log.txt",
        Access::Resource,
        axum::routing::get(get_job_log),
    )
}
