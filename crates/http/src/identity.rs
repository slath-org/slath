// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities of CI jobs. The steps of a job ask for them here, and other
//! services find what they need to check them: who signs them, and with
//! which keys. Anyone can read that, and it says nothing about what's on
//! this instance.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use slath_service::ci_identities;

use crate::AppState;
use crate::api::request::Query;
use crate::auth::bearer;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

const KEYS: &str = "/.well-known/jwks.json";

/// Much shorter than a new key is published before it signs.
const FRESH: &str = "public, max-age=3600";

/// OpenID Connect Discovery 1.0, as far as it's about signed tokens.
async fn discovery(State(state): State<AppState>) -> Result<Response, AppError> {
    if !state.config.ci.enabled {
        return Err(AppError::not_found());
    }
    let issuer = state.config.server.public_url.origin();
    let document = json!({
        "issuer": issuer,
        "jwks_uri": format!("{issuer}{KEYS}"),
        "response_types_supported": ["id_token"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": ["openid"],
        "claims_supported": ci_identities::CLAIMS,
    });
    Ok(([(CACHE_CONTROL, FRESH)], Json(document)).into_response())
}

async fn keys(State(state): State<AppState>) -> Result<Response, AppError> {
    if !state.config.ci.enabled {
        return Err(AppError::not_found());
    }
    let keys = json!({"keys": state.services.identity_keys().await?});
    Ok(([(CACHE_CONTROL, FRESH)], Json(keys)).into_response())
}

#[derive(Deserialize)]
struct Wanted {
    audience: Option<String>,
}

/// An identity for the job whose token comes with the request.
async fn give(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(wanted): Query<Wanted>,
) -> Result<Response, AppError> {
    let detail = "This isn’t the token of a running CI job that may ask for an identity.";
    let refused = || AppError::unauthenticated().detail(detail);
    let token = bearer(&headers).ok_or_else(refused)?;
    let services = &state.services;
    let identity = services.give_identity(token, wanted.audience.as_deref());
    let identity = identity.await?.ok_or_else(refused)?;
    let answer = json!({"value": identity.expose()});
    Ok(([(CACHE_CONTROL, "no-store")], Json(answer)).into_response())
}

/// What jobs use, beside the routes for runners.
pub(crate) fn for_jobs() -> Router<AppState> {
    Router::new().route_as(ci_identities::PATH, Access::Runner, get(give))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/.well-known/openid-configuration",
            Access::PublicRead,
            get(discovery),
        )
        .route_as(KEYS, Access::PublicRead, get(keys))
}
