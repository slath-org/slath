// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! API conventions: rate limits, idempotency keys, and signed pagination
//! cursors.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slath_core::authz::{Credential, Subject};
use slath_db::idempotency::Claim;

use super::ApiSubject;
use crate::AppState;
use crate::auth::ClientIp;
use crate::error::AppError;

/// Token buckets per principal (user ID, or IP for anonymous requests).
#[derive(Debug, Default)]
pub struct RateLimiter {
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl RateLimiter {
    /// How many requests `key` has used of `per_hour` by now, without
    /// taking one (this process only: buckets are in memory).
    pub fn used(&self, key: &str, per_hour: u32) -> u32 {
        let cap = f64::from(per_hour.max(1));
        let Ok(map) = self.buckets.lock() else {
            return 0;
        };
        map.get(key).map_or(0, |(tokens, last)| {
            let now = (*tokens + last.elapsed().as_secs_f64() * cap / 3600.0).min(cap);
            (cap - now).max(0.0).round() as u32
        })
    }

    /// The key and hourly limit a bot's API requests count against.
    #[must_use]
    pub fn bot_key(bot: slath_core::ids::UserId) -> String {
        format!("u:{bot}")
    }

    /// Takes one token; returns (allowed, remaining, seconds until reset).
    fn take(&self, key: &str, per_hour: u32) -> (bool, u32, u64) {
        let cap = f64::from(per_hour.max(1));
        let rate = cap / 3600.0;
        let now = Instant::now();
        let Ok(mut map) = self.buckets.lock() else {
            return (false, 0, 60);
        };
        if map.len() > 100_000 {
            map.retain(|_, (_, t)| now.duration_since(*t).as_secs() < 3600);
        }
        let (tokens, last) = map.entry(key.to_owned()).or_insert((cap, now));
        *tokens = (*tokens + now.duration_since(*last).as_secs_f64() * rate).min(cap);
        *last = now;
        let allowed = *tokens >= 1.0;
        if allowed {
            *tokens -= 1.0;
        }
        let reset = if allowed {
            ((cap - *tokens) / rate).ceil() as u64
        } else {
            ((1.0 - *tokens) / rate).ceil() as u64
        };
        (allowed, tokens.floor() as u32, reset)
    }
}

/// Authenticates once, applies the rate limit, and handles `Idempotency-Key`.
pub async fn api_context(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let (mut parts, body) = req.into_parts();
    let subject = match ApiSubject::from_request_parts(&mut parts, &state).await {
        Ok(s) => s.0,
        Err(e) => return e.into_response(),
    };
    let ip = ClientIp::from_parts(&state, &parts.extensions, &parts.headers);
    let limits = &state.config.limits;
    let (key, per_hour) = match &subject {
        Subject::User {
            id,
            kind: slath_core::authz::UserKind::Bot,
            ..
        } => (format!("u:{id}"), limits.bot_requests_per_hour),
        Subject::User { id, .. } => (format!("u:{id}"), limits.api_requests_per_hour),
        Subject::Job { id, .. } => (format!("job:{id}"), limits.bot_requests_per_hour),
        _ => (
            format!(
                "ip:{}",
                ip.0.map_or_else(|| "unknown".to_owned(), |i| i.to_string())
            ),
            limits.api_anonymous_requests_per_hour,
        ),
    };
    let (allowed, remaining, reset) = state.api_limits.take(&key, per_hour);
    let set_limits = |h: &mut HeaderMap| {
        h.insert("ratelimit-limit", HeaderValue::from(per_hour));
        h.insert("ratelimit-remaining", HeaderValue::from(remaining));
        h.insert("ratelimit-reset", HeaderValue::from(reset));
    };
    if !allowed {
        let mut res = AppError::rate_limited(reset).into_response();
        set_limits(res.headers_mut());
        return res;
    }
    let route = parts
        .extensions
        .get::<axum::extract::MatchedPath>()
        .map_or_else(|| parts.uri.path().to_owned(), |m| m.as_str().to_owned());
    // `/api/mcp` runs other operations, which become events themselves.
    let action = (route != "/api/mcp")
        .then(|| task_action(&subject, &parts.method, &route, parts.uri.path()))
        .flatten();
    // `/api/mcp` would keep a whole JSON-RPC response: tool errors (which
    // are HTTP 200) and a claim's task token among them. Its write tools
    // take the key as an argument instead.
    if route == "/api/mcp" && parts.headers.contains_key("idempotency-key") {
        let mut res = AppError::bad_request("Send idempotency_key as an argument of a write tool.")
            .into_response();
        set_limits(res.headers_mut());
        return res;
    }
    let req = Request::from_parts(parts, body);
    let run = idempotent(&state, &subject, req, |req| next.run(req));
    let mut res = with_order_event(&state, &subject, action, run).await;
    set_limits(res.headers_mut());
    res
}

/// What a task token's write records as its order's event: the method
/// and route below the repository (`POST /issues/{number}/comments`) and
/// the path it named. `None` for reads and for other subjects.
pub(crate) fn task_action(
    subject: &Subject,
    method: &Method,
    route: &str,
    path: &str,
) -> Option<(String, String)> {
    let task = matches!(
        subject,
        Subject::User {
            credential: slath_core::authz::Credential::Task { .. },
            ..
        }
    );
    if !task || matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return None;
    }
    let route = route
        .strip_prefix("/api/v1/repos/{ns}/{repo}")
        .unwrap_or(route);
    Some((format!("{method} {route}"), path.to_owned()))
}

/// Runs an operation in the scope where the service notes which order
/// policy decided it, then records `action` (from [`task_action`]) as an
/// event of the task token's order, allowed or denied.
pub(crate) async fn with_order_event(
    state: &AppState,
    subject: &Subject,
    action: Option<(String, String)>,
    run: impl Future<Output = Response>,
) -> Response {
    let policy = std::sync::Arc::new(std::sync::Mutex::new(None));
    let res = slath_service::work_orders::ORDER_POLICY
        .scope(policy.clone(), run)
        .await;
    if let Some((action, target)) = action {
        let status = res.status();
        let noted = policy.lock().ok().and_then(|p| *p);
        let policy = noted.or((status == StatusCode::FORBIDDEN).then_some("role"));
        state
            .services
            .record_task_request(subject, &action, status.as_u16() < 400, policy, &target)
            .await;
    }
    res
}

/// Runs `req` with `run`, honouring its `Idempotency-Key`.
pub(crate) async fn idempotent<F, Fut>(
    state: &AppState,
    subject: &Subject,
    req: Request,
    run: F,
) -> Response
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output = Response>,
{
    match idempotency_key(req.headers()) {
        Ok(None) => run(req).await,
        Ok(Some(key)) => with_idempotency(state, subject, key, req, run).await,
        Err(e) => e.into_response(),
    }
}

/// [`idempotent`] as a layer, for an MCP write tool's operation (the
/// API's own requests get it from [`api_context`]).
pub(crate) async fn idempotency_layer(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let subject = req
        .extensions()
        .get::<ApiSubject>()
        .map_or(Subject::Anonymous, |s| s.0.clone());
    idempotent(&state, &subject, req, |req| next.run(req)).await
}

/// Authorization a merge request write gets before [`strict_body`] looks
/// at its body, so a malformed body never answers in place of the
/// decision: a repository the caller can't read is `404`, a token without
/// `mrs:write` `403`. The operation then authorizes the write itself.
pub(crate) async fn may_write_merge_requests(
    state: &AppState,
    subject: &Subject,
    namespace: &str,
    name: &str,
) -> Result<(), AppError> {
    state
        .services
        .repo_access(
            subject,
            namespace,
            name,
            slath_core::authz::Action::RepoRead,
        )
        .await?;
    if subject.token_allows(slath_core::authz::Scope::MrsWrite) {
        Ok(())
    } else {
        Err(AppError::forbidden())
    }
}

/// Reads the body of a write to a repository, once the caller may do
/// `action` there: otherwise a malformed body would answer in place of the
/// decision.
pub(crate) async fn body_for<T: serde::de::DeserializeOwned>(
    state: &AppState,
    subject: &Subject,
    (namespace, name): (&str, &str),
    action: slath_core::authz::Action,
    body: serde_json::Value,
) -> Result<T, AppError> {
    let services = &state.services;
    services
        .repo_access(subject, namespace, name, action)
        .await?;
    strict_body(body)
}

/// Reads a request body into `T`, refusing what it doesn't know: the
/// bodies of the agents' write tools say which member is wrong (an
/// unknown one, such as `tool` for `tools`, or one of the wrong type) in
/// a 422, instead of a bare one or of dropping the member unread.
pub(crate) fn strict_body<T: serde::de::DeserializeOwned>(
    body: serde_json::Value,
) -> Result<T, AppError> {
    serde_path_to_error::deserialize(body).map_err(|e| {
        let path = e.path().to_string();
        let field = if path == "." { "body".to_owned() } else { path };
        AppError::validation(vec![crate::error::FieldError {
            field,
            code: "invalid".to_owned(),
            message: format!("This isn't a valid request: {}.", e.inner()),
        }])
    })
}

/// Whether `k` has an idempotency key's syntax: 1 to 128 characters from
/// `A-Z`, `a-z`, `0-9`, `_`, and `-`.
pub(crate) fn valid_idempotency_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, AppError> {
    let Some(v) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let k = v.to_str().unwrap_or("");
    if !valid_idempotency_key(k) {
        return Err(AppError::validation(vec![crate::error::FieldError {
            field: "Idempotency-Key".to_owned(),
            code: "invalid".to_owned(),
            message: "Use 1 to 128 characters from A-Z, a-z, 0-9, \"_\", and \"-\".".to_owned(),
        }]));
    }
    Ok(Some(k.to_owned()))
}

async fn with_idempotency<F, Fut>(
    state: &AppState,
    subject: &Subject,
    key: String,
    req: Request,
    run: F,
) -> Response
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output = Response>,
{
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return run(req).await;
    }
    let Subject::User { id, credential, .. } = subject else {
        return run(req).await;
    };
    let principal = *id.as_uuid();
    // A stored response is replayed without running the request again, so
    // its authorization doesn't run either: only the credential that made it
    // may read it back. A renewed task token is the same order's.
    let made_by = match credential {
        Credential::Session | Credential::SshKey { .. } => String::from("session"),
        Credential::Token { id, .. } => format!("token:{}", id.as_uuid()),
        Credential::Task { order_id, .. } => format!("order:{order_id}"),
    };
    let (parts, body) = req.into_parts();
    let limit = state.config.limits.http_max_body_bytes.as_usize();
    let Ok(bytes) = axum::body::to_bytes(body, limit).await else {
        return AppError::from_status(StatusCode::PAYLOAD_TOO_LARGE).into_response();
    };
    let path = parts
        .uri
        .path_and_query()
        .map_or("", |p| p.as_str())
        .to_owned();
    let mut h = Sha256::new();
    h.update(&made_by);
    h.update([0]);
    h.update(parts.method.as_str());
    h.update([0]);
    h.update(&path);
    h.update([0]);
    h.update(&bytes);
    let digest = h.finalize();
    let claim = slath_db::idempotency::claim(
        &state.pool,
        principal,
        &key,
        parts.method.as_str(),
        &path,
        &digest,
    )
    .await;
    match claim {
        Err(e) => return AppError::internal(&e).into_response(),
        Ok(Claim::Mismatch) => {
            return AppError::with_code(
                StatusCode::UNPROCESSABLE_ENTITY,
                "idempotency_key_reused",
                "Idempotency key reused",
            )
            .detail("This Idempotency-Key was used for a different request in the last 24 hours.")
            .into_response();
        }
        Ok(Claim::InProgress) => {
            return AppError::with_code(
                StatusCode::CONFLICT,
                "idempotency_in_progress",
                "Request in progress",
            )
            .detail("A request with this Idempotency-Key is still running.")
            .into_response();
        }
        Ok(Claim::Replay { status, response }) => return replay(status, &response),
        Ok(Claim::Fresh) => {}
    }
    let res = run(Request::from_parts(parts, Body::from(bytes))).await;
    // Only successes are kept. A refused request changed nothing, so its
    // retry runs again: it gets the full error again, and a corrected body
    // may reuse the key.
    let status = res.status();
    if status.is_client_error() || status.is_server_error() {
        let _ = slath_db::idempotency::release(&state.pool, principal, &key).await;
        return res;
    }
    // A response that carries a credential (`no-store`) is never kept: a
    // retry makes a new one instead of reading the old one back.
    if res
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|d| d.trim().eq_ignore_ascii_case("no-store"))
        })
    {
        let _ = slath_db::idempotency::release(&state.pool, principal, &key).await;
        return res;
    }
    let (rparts, rbody) = res.into_parts();
    let Ok(rbytes) = axum::body::to_bytes(rbody, 16 * 1024 * 1024).await else {
        let _ = slath_db::idempotency::release(&state.pool, principal, &key).await;
        return AppError::internal(&"response too large to store").into_response();
    };
    let ct = rparts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let stored = serde_json::json!({
        "content_type": ct,
        "location": rparts.headers.get(header::LOCATION).and_then(|v| v.to_str().ok()),
        "body": String::from_utf8_lossy(&rbytes),
    });
    if let Err(e) = slath_db::idempotency::complete(
        &state.pool,
        principal,
        &key,
        i32::from(status.as_u16()),
        &stored,
    )
    .await
    {
        tracing::warn!(error = %e, "storing an idempotent response failed");
    }
    Response::from_parts(rparts, Body::from(rbytes))
}

fn replay(status: i32, stored: &serde_json::Value) -> Response {
    let status = u16::try_from(status)
        .ok()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .unwrap_or(StatusCode::OK);
    let body = stored
        .get("body")
        .and_then(|b| b.as_str())
        .unwrap_or("")
        .to_owned();
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    if let Some(ct) = stored
        .get("content_type")
        .and_then(|c| c.as_str())
        .and_then(|c| HeaderValue::from_str(c).ok())
    {
        h.insert(header::CONTENT_TYPE, ct);
    }
    if let Some(l) = stored
        .get("location")
        .and_then(|c| c.as_str())
        .and_then(|c| HeaderValue::from_str(c).ok())
    {
        h.insert(header::LOCATION, l);
    }
    h.insert("idempotency-replayed", HeaderValue::from_static("true"));
    res
}

/// `?limit=&cursor=` of list endpoints.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageParams {
    /// Items per page (1 to the instance's maximum, default 30).
    pub limit: Option<usize>,
    /// The `next_cursor` of the previous page.
    pub cursor: Option<String>,
}

impl PageParams {
    /// The page size, clamped to `1..=max`.
    #[must_use]
    pub fn limit(&self, max: usize) -> usize {
        self.limit.unwrap_or(30).clamp(1, max)
    }

    /// The offset encoded in a signed cursor (0 without a cursor).
    pub fn offset(&self, state: &AppState) -> Result<usize, AppError> {
        let Some(c) = &self.cursor else { return Ok(0) };
        let (payload, mac) = c.split_once('.').ok_or_else(bad_cursor)?;
        if !state.services.cursors.verify(payload, mac) {
            return Err(bad_cursor());
        }
        let raw = URL_SAFE_NO_PAD.decode(payload).map_err(|_| bad_cursor())?;
        let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| bad_cursor())?;
        v.get("o")
            .and_then(serde_json::Value::as_u64)
            .and_then(|o| usize::try_from(o).ok())
            .ok_or_else(bad_cursor)
    }
}

fn bad_cursor() -> AppError {
    AppError::validation(vec![crate::error::FieldError {
        field: "cursor".to_owned(),
        code: "invalid".to_owned(),
        message: "The cursor is invalid; start from the first page.".to_owned(),
    }])
}

/// A signed cursor for the page starting at `offset`.
#[must_use]
pub fn cursor(state: &AppState, offset: usize) -> String {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::json!({ "o": offset }).to_string());
    let mac = state.services.cursors.token(&payload);
    format!("{payload}.{mac}")
}

/// Cuts one page out of `items` (fetched with one extra to detect more) and
/// returns the page with the next cursor and a `Link` header.
pub fn page<T: serde::Serialize>(
    state: &AppState,
    uri: &axum::http::Uri,
    mut items: Vec<T>,
    offset: usize,
    limit: usize,
) -> Response {
    let more = items.len() > limit;
    items.truncate(limit);
    page_of(state, uri, items, offset, limit, more)
}

/// The address of the next page, with the filters of this one.
fn next_page(uri: &axum::http::Uri, limit: usize, cursor: &str) -> String {
    let is_kept = |part: &&str| {
        let name = part.split('=').next().unwrap_or_default();
        !part.is_empty() && !matches!(name, "limit" | "cursor")
    };
    let parts = uri.query().unwrap_or_default().split('&').filter(is_kept);
    let filters: String = parts.map(|part| format!("{part}&")).collect();
    format!("{}?{filters}limit={limit}&cursor={cursor}", uri.path())
}

/// A page whose items were filtered after fetching `limit` rows from
/// `offset` (so it may be shorter); `more` says whether rows follow.
pub fn page_of<T: serde::Serialize>(
    state: &AppState,
    uri: &axum::http::Uri,
    items: Vec<T>,
    offset: usize,
    limit: usize,
    more: bool,
) -> Response {
    let next = more.then(|| cursor(state, offset + limit));
    let mut res =
        axum::Json(serde_json::json!({ "items": items, "next_cursor": next })).into_response();
    if let Some(n) = &next {
        let link = format!("<{}>; rel=\"next\"", next_page(uri, limit, n));
        if let Ok(v) = HeaderValue::from_str(&link) {
            res.headers_mut().insert(header::LINK, v);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::next_page;

    #[test]
    fn the_next_page_keeps_the_filters() {
        let next = |uri: &str| next_page(&uri.parse().unwrap(), 5, "abc.def");
        let plain = "/api/v1/repos/a/b/issues?limit=5&cursor=abc.def";
        assert_eq!(next("/api/v1/repos/a/b/issues"), plain);
        assert_eq!(next("/api/v1/repos/a/b/issues?limit=9&cursor=x"), plain);
        assert_eq!(
            next("/i?state=open&cursor=x&labels=a%20b,c&limit=9&author=limit"),
            "/i?state=open&labels=a%20b,c&author=limit&limit=5&cursor=abc.def"
        );
    }
}
