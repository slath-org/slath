// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI runners call, below `/api/runner/v1`. The types are in
//! `slath-runner-protocol`, which the runner shares. No account gets in
//! here, and a runner's credential works nowhere else.

use axum::body::{Body, HttpBody as _};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt as _;
use slath_db::runners::Runner;
use slath_runner_protocol::version::{CURRENT, HEADER, Side, check};
use slath_runner_protocol::{
    Answer, Artifact, Artifacts, NextTask, Offer, Register, Registered, Report, Upload,
};
use slath_service::ci_artifacts::write_problem;
use tokio_util::io::ReaderStream;

use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Refuses a runner whose version of the protocol the server doesn't know,
/// before anything looks at the body.
async fn known_version(req: Request, next: Next) -> Result<Response, AppError> {
    let theirs = req.headers().get(HEADER).and_then(|v| v.to_str().ok());
    check(theirs, Side::Runner).map_err(|mismatch| AppError::bad_request(mismatch.to_string()))?;
    Ok(next.run(req).await)
}

/// Tells the runner the server's version with every answer, also with one
/// that refuses the runner's.
pub async fn send_version(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut()
        .insert(HeaderName::from_static(HEADER), HeaderValue::from(CURRENT));
    res
}

async fn register(
    State(state): State<AppState>,
    Json(request): Json<Register>,
) -> Result<Json<Registered>, AppError> {
    Ok(Json(state.services.register_runner(&request).await?))
}

/// The runner whose credential came with the request.
struct Known(Runner);

impl FromRequestParts<AppState> for Known {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let given = parts.headers.get(header::AUTHORIZATION);
        let given = given.and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
        let runner = match given {
            Some(credential) => {
                state
                    .services
                    .authenticate_runner(credential.trim())
                    .await?
            }
            None => None,
        };
        let detail = "The runner's credential isn't valid, or it was removed.";
        let runner = runner.ok_or_else(|| AppError::unauthenticated().detail(detail))?;
        Ok(Self(runner))
    }
}

async fn next_task(
    State(state): State<AppState>,
    Known(runner): Known,
    Json(request): Json<NextTask>,
) -> Result<Json<Offer>, AppError> {
    Ok(Json(state.services.next_task(&runner, &request).await?))
}

async fn report(
    State(state): State<AppState>,
    Known(runner): Known,
    Path(task): Path<String>,
    Json(report): Json<Report>,
) -> Result<Json<Answer>, AppError> {
    let services = &state.services;
    Ok(Json(services.report_task(&runner, &task, report).await?))
}

async fn artifacts(
    State(state): State<AppState>,
    Known(runner): Known,
    Path(task): Path<String>,
) -> Result<Json<Artifacts>, AppError> {
    let artifacts = state.services.task_artifacts(&runner, &task).await?;
    Ok(Json(Artifacts { artifacts }))
}

async fn upload(
    State(state): State<AppState>,
    Known(runner): Known,
    Path(task): Path<String>,
    Query(upload): Query<Upload>,
    body: Body,
) -> Result<Json<Artifact>, AppError> {
    let services = &state.services;
    let size = body.size_hint().exact();
    let size = size.ok_or_else(|| AppError::bad_request("It needs a `Content-Length`."))?;
    let writer = services.artifact_writer(&runner, &task, &upload, size);
    let mut writer = writer.await?;
    let mut parts = body.into_data_stream();
    while let Some(part) = parts.next().await {
        let part = part.map_err(|_| AppError::bad_request("The upload was interrupted."))?;
        writer.write(&part).await.map_err(write_problem)?;
    }
    let content = writer.finish().await.map_err(|e| AppError::internal(&e))?;
    let stored = services.store_artifact(&runner, &task, &upload, content);
    Ok(Json(stored.await?))
}

async fn download(
    State(state): State<AppState>,
    Known(runner): Known,
    Path((task, artifact)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let found = state.services.task_artifact(&runner, (&task, &artifact));
    let (file, size) = found.await?;
    let mut res = Body::from_stream(ReaderStream::with_capacity(file, 64 * 1024)).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    let any = HeaderValue::from_static("application/octet-stream");
    headers.insert(header::CONTENT_TYPE, any);
    Ok(res)
}

/// The largest report as JSON: its rows, and the outputs, in which each
/// character may be escaped.
fn report_limit(limits: &slath_core::config::Limits) -> usize {
    let outputs = limits.ci_output_bytes.as_usize().saturating_mul(6);
    let rows = limits.ci_report_bytes.as_usize();
    rows.saturating_add(outputs).saturating_add(256 * 1024)
}

pub fn router(limits: &slath_core::config::Limits) -> Router<AppState> {
    Router::new()
        .route_as("/api/runner/v1/register", Access::Runner, post(register))
        .route_as("/api/runner/v1/tasks/next", Access::Runner, post(next_task))
        .route_as(
            "/api/runner/v1/tasks/{id}/report",
            Access::Runner,
            post(report).layer(DefaultBodyLimit::max(report_limit(limits))),
        )
        .route_as(
            "/api/runner/v1/tasks/{id}/artifacts",
            Access::Runner,
            // The size is checked before the content is read.
            get(artifacts)
                .post(upload)
                .layer(DefaultBodyLimit::disable()),
        )
        .route_as(
            "/api/runner/v1/tasks/{id}/artifacts/{artifact}",
            Access::Runner,
            get(download),
        )
        .route_layer(axum::middleware::from_fn(known_version))
}
