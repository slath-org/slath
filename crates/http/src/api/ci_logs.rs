// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `…/runs/{number}/jobs/{job}/log.txt`: what a CI job has printed.

use std::io::SeekFrom;
use std::ops::Range;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use slath_core::authz::Visibility;
use slath_service::ci_logs::{Log, LogQuery};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use utoipa::IntoParams;

use super::ApiSubject;
use crate::AppState;
use crate::error::{AppError, FieldError};
use crate::routes::{Access, RouteExt};

/// How much of a log is read at once.
const CHUNK: usize = 64 * 1024;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CiLogQuery {
    /// Only what this step has printed, by its number in the run.
    #[param(minimum = 1)]
    pub step: Option<u32>,
    /// Only the last lines, at most so many.
    pub tail: Option<u64>,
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
    let log = services.ci_log(&s, (&ns, &repo), (number, &job), query);
    let range = headers.get(header::RANGE);
    respond(log.await?, range.and_then(|range| range.to_str().ok())).await
}

async fn respond(log: Log, range: Option<&str>) -> Result<Response, AppError> {
    let size = log.bytes.end - log.bytes.start;
    let (status, part) = match range.map_or(Wanted::All, |range| wanted(range, size)) {
        Wanted::All => (StatusCode::OK, 0..size),
        Wanted::Part(part) => (StatusCode::PARTIAL_CONTENT, part),
        Wanted::Nothing => {
            let status = StatusCode::RANGE_NOT_SATISFIABLE;
            let e =
                AppError::with_code(status, "range_not_satisfiable", "The log has nothing there");
            let mut res = e.into_response();
            set(&mut res, header::CONTENT_RANGE, &format!("bytes */{size}"))?;
            return Ok(res);
        }
    };
    let count = part.end - part.start;
    let body = match log.file {
        Some(mut file) if count > 0 => {
            let from = SeekFrom::Start(log.bytes.start + part.start);
            file.seek(from).await.map_err(|e| AppError::internal(&e))?;
            Body::from_stream(ReaderStream::with_capacity(file.take(count), CHUNK))
        }
        _ => Body::empty(),
    };
    let mut res = (status, body).into_response();
    if status == StatusCode::PARTIAL_CONTENT {
        let place = format!("bytes {}-{}/{size}", part.start, part.end - 1);
        set(&mut res, header::CONTENT_RANGE, &place)?;
    }
    set(&mut res, header::CONTENT_LENGTH, &count.to_string())?;
    let cache = match log.visibility {
        Visibility::Public => "no-cache",
        _ => "private, no-store",
    };
    for (name, value) in [
        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        (header::ACCEPT_RANGES, "bytes"),
        (header::CACHE_CONTROL, cache),
        (
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        res.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    Ok(res)
}

fn set(res: &mut Response, name: header::HeaderName, value: &str) -> Result<(), AppError> {
    let value = HeaderValue::from_str(value).map_err(|e| AppError::internal(&e))?;
    res.headers_mut().insert(name, value);
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    All,
    Part(Range<u64>),
    /// It starts after the end.
    Nothing,
}

/// What a `Range` header asks for. As the standard allows, everything but a
/// single range of bytes is taken as if it weren't there.
fn wanted(range: &str, size: u64) -> Wanted {
    let Some((first, last)) = range
        .strip_prefix("bytes=")
        .and_then(|range| range.trim().split_once('-'))
    else {
        return Wanted::All;
    };
    let number = |text: &str| -> Option<u64> {
        let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // One that's too large is after every end.
        is_number.then(|| text.parse().unwrap_or(u64::MAX))
    };
    let part = match (number(first), number(last)) {
        (Some(first), Some(last)) if first <= last => first..last.saturating_add(1).min(size),
        (Some(first), None) if last.is_empty() => first..size,
        (None, Some(count)) if first.is_empty() => size.saturating_sub(count)..size,
        _ => return Wanted::All,
    };
    if part.is_empty() {
        Wanted::Nothing
    } else {
        Wanted::Part(part)
    }
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/runs/{number}/jobs/{job}/log.txt",
        Access::Resource,
        axum::routing::get(get_job_log),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_one_part_or_ignored() {
        for (range, part) in [
            ("bytes=0-", 0..10),
            ("bytes=4-", 4..10),
            ("bytes=2-4", 2..5),
            ("bytes=9-9", 9..10),
            ("bytes=5-99999999999999999999999", 5..10),
            ("bytes=-3", 7..10),
            ("bytes=-30", 0..10),
        ] {
            assert_eq!(wanted(range, 10), Wanted::Part(part), "{range}");
        }
        for range in [
            "bytes=10-",
            "bytes=10-20",
            "bytes=-0",
            "bytes=99999999999999999999-",
        ] {
            assert_eq!(wanted(range, 10), Wanted::Nothing, "{range}");
        }
        assert_eq!(wanted("bytes=0-", 0), Wanted::Nothing);
        for range in [
            "",
            "bytes",
            "bytes=",
            "bytes=-",
            "bytes=4-2",
            "bytes=a-b",
            "bytes=+1-2",
            "bytes=0-1,3-4",
            "lines=0-1",
        ] {
            assert_eq!(wanted(range, 10), Wanted::All, "{range}");
        }
    }
}
