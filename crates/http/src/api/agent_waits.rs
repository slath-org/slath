// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `wait` and `version` on the agent reads (the iteration and a work order's
//! state read): the answer comes once it differs from the last one. This
//! runs as a layer around content trust, so that the version is made from
//! what the caller gets, and inside the byte budget, which cuts the answer
//! without changing its version.

use std::time::Duration;

use axum::body::Body;
use axum::extract::{FromRequestParts, MatchedPath, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::ApiSubject;
use crate::AppState;
use crate::error::{AppError, FieldError};

const ITERATION: &str = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/iteration";
const ORDER_STATE: &str = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/state";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Iteration,
    WorkOrder,
}

/// Gives the agent reads their version, and lets them wait for the next one.
pub async fn agent_wait(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>();
    let kind = match route.map(MatchedPath::as_str) {
        Some(ITERATION) => Kind::Iteration,
        Some(ORDER_STATE) => Kind::WorkOrder,
        _ => return next.run(req).await,
    };
    let (parts, _) = req.into_parts();
    let read = Read { kind, parts, next };
    let Some(seconds) = parameter(&read.parts, "wait").map(str::to_owned) else {
        return read.once(false).await.into_response();
    };
    match read.wait(&state, &seconds).await {
        Ok(answer) => answer.into_response(),
        Err(e) => e.into_response(),
    }
}

fn parameter<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    let all = parts.uri.query().into_iter().flat_map(|q| q.split('&'));
    all.filter_map(|given| given.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

struct Read {
    kind: Kind,
    parts: Parts,
    next: Next,
}

/// What the read answers.
enum Answer {
    /// A refusal, or a merge request that content trust withholds.
    Final(Response),
    Versioned(axum::http::response::Parts, Value, String),
}

impl Read {
    /// Answers as soon as the version isn't the given one anymore.
    async fn wait(mut self, state: &AppState, seconds: &str) -> Result<Answer, AppError> {
        let seconds = seconds.parse::<u64>().ok().filter(|s| *s > 0);
        let seconds = seconds.ok_or_else(|| {
            AppError::validation(vec![FieldError {
                field: "wait".to_owned(),
                code: "invalid".to_owned(),
                message: "Use a number of seconds of at least 1.".to_owned(),
            }])
        })?;
        let longest = state.config.limits.agent_wait.get();
        let end = Instant::now() + Duration::from_secs(seconds).min(longest);
        let mut version = parameter(&self.parts, "version").map(str::to_owned);

        let subject = ApiSubject::from_request_parts(&mut self.parts, state)
            .await?
            .0;
        let path = Path::<(String, String, i32)>::from_request_parts(&mut self.parts, state).await;
        let Ok(Path((ns, repo, number))) = path else {
            return Ok(self.once(false).await);
        };
        let (services, repo) = (&state.services, (ns.as_str(), repo.as_str()));
        let watched = match self.kind {
            Kind::Iteration => services.watched_mr(&subject, repo, number).await?,
            Kind::WorkOrder => services.watched_work_order(&subject, repo, number).await?,
        };
        let Some(mut wait) = services.begin_wait(&subject, watched).await? else {
            return Err(AppError::too_many_waits());
        };
        let (mut is_first, mut is_last) = (true, false);
        loop {
            let answer = self.once(!is_first).await;
            let Answer::Versioned(_, _, current) = &answer else {
                return Ok(answer);
            };
            let is_new = version.as_ref().is_some_and(|version| version != current);
            if is_new || is_last {
                return Ok(answer);
            }
            version.get_or_insert_with(|| current.clone());
            is_first = false;
            is_last = !wait.has_news(end).await;
        }
    }

    /// Runs the read. Later on, the token is checked again.
    async fn once(&self, is_later: bool) -> Answer {
        let mut parts = self.parts.clone();
        if is_later {
            parts.extensions.remove::<ApiSubject>();
        }
        let next = self.next.clone();
        let res = next.run(Request::from_parts(parts, Body::empty())).await;
        if res.status() != StatusCode::OK {
            return Answer::Final(res);
        }
        let (parts, body) = res.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
            let e = AppError::internal(&"reading a response failed");
            return Answer::Final(e.into_response());
        };
        let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
            let e = AppError::internal(&"an agent read isn't JSON");
            return Answer::Final(e.into_response());
        };
        if body.get("withheld") == Some(&Value::Bool(true)) {
            return Answer::Final(Response::from_parts(parts, Body::from(bytes)));
        }
        let version = version(self.kind, &body);
        Answer::Versioned(parts, body, version)
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        match self {
            Self::Final(res) => res,
            Self::Versioned(mut parts, mut body, version) => {
                body["version"] = Value::String(version);
                parts.headers.remove(header::CONTENT_LENGTH);
                parts.headers.remove(header::ETAG);
                Response::from_parts(parts, Body::from(body.to_string()))
            }
        }
    }
}

/// Differs whenever something in the answer has changed that an agent would
/// act on, but not with how far a run or a merge queue is, or how long a run
/// may still take.
fn version(kind: Kind, body: &Value) -> String {
    let mut content = body.clone();
    if let Some(fields) = content.as_object_mut() {
        // Neither these nor what was left out are the same for each query.
        for field in ["version", "interdiff", "scope_tree", "omitted"] {
            fields.remove(field);
        }
    }
    if kind == Kind::Iteration {
        let runs = body["open_runs"].as_array().into_iter().flatten();
        content["open_runs"] = runs.map(|run| run["number"].clone()).collect();
        // Whether it's in a queue, and what stops it there.
        if let Some(waits_for) = body["queue"].get("waits_for") {
            content["queue"] = serde_json::json!({"waits_for": waits_for});
        }
    }
    let hash = Sha256::digest(content.to_string());
    hash.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_version_changes_with_what_matters_only() {
        let body = json!({
            "revision": {"seq": 1}, "failing_checks": [], "threads": [], "mergeability": {},
            "open_runs": [{"number": 7, "jobs": {"running": 1}, "estimate": null}],
            "interdiff": null,
            "queue": {"position": 3, "state": "waiting", "waits_for": null},
        });
        let first = version(Kind::Iteration, &body);
        let with = |pointer: &str, value: Value| {
            let mut body = body.clone();
            if let Some(slot) = body.pointer_mut(pointer) {
                *slot = value;
            }
            version(Kind::Iteration, &body)
        };
        assert_eq!(first.len(), 32);
        assert_eq!(first, with("/open_runs/0/jobs/running", json!(2)));
        assert_eq!(first, with("/open_runs/0/estimate", json!({})));
        assert_eq!(first, with("/interdiff", json!({"text": "x"})));
        assert_eq!(first, with("/queue/position", json!(2)));
        assert_eq!(first, with("/queue/state", json!("testing")));
        assert_ne!(first, with("/queue/waits_for", json!("It conflicts.")));
        assert_ne!(first, with("/queue", json!(null)));
        assert_ne!(first, with("/open_runs", json!([])));
        assert_ne!(first, with("/revision/seq", json!(2)));
        assert_ne!(first, with("/threads", json!([{"id": 1}])));
        // Whatever is added to the answer counts too.
        let mut more = body.clone();
        more["another"] = json!([]);
        assert_ne!(first, version(Kind::Iteration, &more));
    }
}
