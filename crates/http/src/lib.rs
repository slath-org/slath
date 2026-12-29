// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP surface of `slath serve` and the internal IPC endpoint.
//!
#![forbid(unsafe_code)]

pub mod api;
pub mod assets;
pub mod attachments;
pub mod auth;
pub mod docs;
pub mod error;
pub mod githttp;
pub mod health;
pub mod identity;
pub mod ipc;
pub mod metrics;
pub mod middleware;
pub mod plain;
mod ranges;
pub mod references;
mod robots;
pub mod routes;
pub mod runner_api;
pub mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use crate::routes::{Access, RouteExt};
use axum::extract::DefaultBodyLimit;
use slath_core::config::Config;
use slath_db::PgPool;
use slath_git::Runner;

/// Shared state of the HTTP server. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub pool: PgPool,
    pub runner: Runner,
    pub assets: Arc<assets::Assets>,
    pub metrics: Arc<metrics::Metrics>,
    pub liveness: Arc<health::Liveness>,
    pub hooks: Arc<ipc::HookRegistry>,
    pub ipc_socket: PathBuf,
    pub services: slath_service::Services,
    pub trusted_proxies: Arc<auth::TrustedProxies>,
    /// API rate limits per principal.
    pub api_limits: Arc<api::support::RateLimiter>,
    /// Limits concurrent archive downloads (`limits.archive_max_concurrent`).
    pub archives: Arc<tokio::sync::Semaphore>,
}

/// Everything [`AppState::new`] needs.
pub struct StateParts {
    pub config: Arc<Config>,
    pub pool: PgPool,
    pub runner: Runner,
    pub hooks: Arc<ipc::HookRegistry>,
    pub ipc_socket: PathBuf,
    pub services: slath_service::Services,
}

impl AppState {
    pub fn new(p: StateParts, metrics: Arc<metrics::Metrics>) -> Result<Self, String> {
        let trusted_proxies = auth::TrustedProxies::parse(&p.config.server.trusted_proxies)?;
        let assets = Arc::new(assets::Assets::embedded());
        let _ = p.services.icons_url.set(assets.url("icons.svg"));
        Ok(Self {
            api_limits: Arc::default(),
            archives: Arc::new(tokio::sync::Semaphore::new(
                p.config.limits.archive_max_concurrent.max(1),
            )),
            trusted_proxies: Arc::new(trusted_proxies),
            services: p.services,
            config: p.config,
            pool: p.pool,
            runner: p.runner,
            assets,
            metrics,
            liveness: Arc::default(),
            hooks: p.hooks,
            ipc_socket: p.ipc_socket,
        })
    }
}

/// Liveness, readiness, and CSP reports.
fn probes() -> axum::Router<AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route_as("/-/healthz", Access::Public, get(health::healthz))
        .route_as("/-/readyz", Access::Public, get(health::readyz))
        .route_as(
            "/-/csp-report",
            Access::Public,
            post(health::csp_report).layer(DefaultBodyLimit::max(64 * 1024)),
        )
}

/// The complete router.
pub fn router(state: AppState) -> axum::Router {
    use axum::middleware::from_fn_with_state;
    let body_limit = state.config.limits.http_max_body_bytes.as_usize();
    let pages = ui::router()
        .fallback(ui::fallback)
        .layer(from_fn_with_state(
            state.clone(),
            middleware::maintenance_guard,
        ))
        .layer(from_fn_with_state(state.clone(), auth::csrf))
        .layer(from_fn_with_state(state.clone(), auth::resolve))
        .layer(from_fn_with_state(state.clone(), middleware::render_errors))
        .layer(DefaultBodyLimit::max(body_limit));
    let api = api::router()
        .layer(from_fn_with_state(
            state.clone(),
            middleware::maintenance_guard,
        ))
        .layer(from_fn_with_state(
            state.clone(),
            api::content_trust::content_trust,
        ))
        .layer(axum::middleware::from_fn(
            api::content_trust::hidden_characters,
        ))
        .layer(from_fn_with_state(
            state.clone(),
            api::agent_waits::agent_wait,
        ))
        .layer(axum::middleware::from_fn(api::budget::byte_budget))
        .layer(from_fn_with_state(state.clone(), api::support::api_context))
        .layer(from_fn_with_state(state.clone(), middleware::render_errors))
        .layer(DefaultBodyLimit::max(body_limit));
    let runners = runner_api::router(&state.config.limits)
        .merge(identity::for_jobs())
        .layer(from_fn_with_state(
            state.clone(),
            middleware::maintenance_guard,
        ))
        .layer(from_fn_with_state(state.clone(), middleware::render_errors))
        .layer(axum::middleware::from_fn(runner_api::send_version))
        .layer(DefaultBodyLimit::max(body_limit));
    axum::Router::new()
        .merge(githttp::router())
        .merge(probes())
        .merge(identity::router())
        .merge(robots::router())
        .merge(docs::router())
        .merge(api)
        .merge(runners)
        .merge(pages)
        .layer(from_fn_with_state(
            state.clone(),
            middleware::security_headers,
        ))
        .layer(from_fn_with_state(
            state.clone(),
            middleware::request_context,
        ))
        .with_state(state)
}
