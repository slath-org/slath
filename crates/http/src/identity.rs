// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What other services need to check the identities of CI jobs: who signs
//! them, and with which keys. Anyone can read it, and it says nothing about
//! what's on this instance.

use axum::extract::State;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use crate::AppState;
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

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/.well-known/openid-configuration",
            Access::PublicRead,
            get(discovery),
        )
        .route_as(KEYS, Access::PublicRead, get(keys))
}
