// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI runners call, below `/api/runner/v1`. The types are in
//! `slath-runner-protocol`, which the runner shares. No account gets in
//! here, and a runner's credential works nowhere else.

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use slath_db::runners::Runner;
use slath_runner_protocol::version::{CURRENT, HEADER, Side, check};
use slath_runner_protocol::{NextTask, Offer, Register, Registered};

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

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as("/api/runner/v1/register", Access::Runner, post(register))
        .route_as("/api/runner/v1/tasks/next", Access::Runner, post(next_task))
        .route_layer(axum::middleware::from_fn(known_version))
}
