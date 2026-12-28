// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The state of a merge request or a work order in one read: what an
//! agent needs to bring a person up to speed. Each item is what one of the
//! individual endpoints returns, run through the same router as the same
//! caller, so authorization and every field are theirs by construction.
//! Nothing is stored and no model is asked.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use slath_service::ci_failures::IN_AN_ANSWER;
use utoipa::ToSchema;

use super::ApiSubject;
use super::request::Query;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// One item of a state read.
#[derive(Serialize, ToSchema)]
pub struct StateItem {
    /// `goal`, `plan`, `plan_approval`, `instructions`, `merge_request`,
    /// `change_version`, `status`, `failed_job`, `approval`, `verdict`,
    /// `open_thread`, or `merge_blocker`.
    pub kind: &'static str,
    /// The API path of the record it comes from.
    pub record: String,
    /// `observed` (Slath saw it), `reported` (an authenticated reporter
    /// says so), `claimed` (someone states it), or `decided` (a person's
    /// or bot's verdict).
    pub evidence: &'static str,
    /// What that record's endpoint returns for it.
    #[schema(value_type = Object)]
    pub value: Value,
}

/// A state read.
#[derive(Serialize, ToSchema)]
pub struct StateBody {
    /// For a work order: changes with what's in `items`. Send it with `wait`
    /// for the next answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub items: Vec<StateItem>,
    /// What was left out, by kind and merge request, each with the
    /// endpoint that returns all of it; `[]` when nothing was.
    pub omitted: Vec<StateOmitted>,
}

/// Items of one kind that were left out.
#[derive(Serialize, ToSchema)]
pub struct StateOmitted {
    /// `plan`, `status`, `failed_job`, `approval`, `verdict`,
    /// `open_thread`, or `change_version`.
    pub kind: String,
    /// The merge request the items belong to; `null` for an order's plans.
    pub merge_request: Option<i32>,
    /// How many items were returned.
    pub returned: usize,
    /// How many there are.
    pub total: usize,
    /// `budget` (cut to fit `max_bytes`), or `limit` for failed jobs past
    /// the first ten.
    pub reason: &'static str,
    /// The API path that returns all of them.
    pub next: String,
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StateQuery {
    /// The most bytes the response may have (at least 1024). The goal,
    /// accountable person, merge blockers, plan approval, and instructions
    /// are never cut; plans, statuses, failed jobs, approvals, verdicts,
    /// open threads, then change versions fill what's left, by whole items, and
    /// `omitted` lists what was cut.
    #[param(value_type = Option<u64>, minimum = 1024)]
    pub max_bytes: Option<String>,
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OrderStateQuery {
    /// The most bytes the response may have (at least 1024), as for a merge
    /// request's state.
    #[param(value_type = Option<u64>, minimum = 1024)]
    pub max_bytes: Option<String>,
    /// Answers as soon as `version` changes, or after so many seconds
    /// (`limits.agent_wait` at most) with what there is. Needs a token.
    #[param(value_type = Option<u64>, minimum = 1)]
    pub wait: Option<String>,
    /// With `wait`: the `version` of your last answer. If it's outdated
    /// already, the answer comes at once, so you miss nothing.
    pub version: Option<String>,
}

/// Refuses a `max_bytes` that isn't an integer of at least 1024.
fn check_budget(given: Option<&String>) -> Result<(), Box<Response>> {
    super::budget::max_bytes(given.map(|v| format!("max_bytes={v}")).as_deref())
        .map(|_| ())
        .map_err(|e| Box::new(e.into_response()))
}

fn state_body(items: Vec<StateItem>, omitted: Vec<StateOmitted>) -> Response {
    let body = StateBody {
        // The layer for waits fills it in, once the answer is complete.
        version: None,
        items,
        omitted,
    };
    (StatusCode::OK, axum::Json(body)).into_response()
}

/// Runs `GET path` as the caller; its JSON body, or the refusal as is.
/// A refusal passed on as the record's endpoint gave it.
type Refusal = Box<Response>;

async fn get(state: &AppState, parts: &Parts, path: &str) -> Result<Value, Refusal> {
    match super::mcp::run(state, parts, path).await {
        Ok((status, _, body)) if status.is_success() => {
            serde_json::from_slice(&body).map_err(|e| {
                tracing::error!(error = %e, path, "a state read's record isn't JSON");
                Box::new(AppError::internal(&e).into_response())
            })
        }
        Ok((status, ct, body)) => {
            tracing::debug!(%status, path, "a state read's record refused");
            Err(Box::new(
                (status, [(axum::http::header::CONTENT_TYPE, ct)], body).into_response(),
            ))
        }
        Err(e) => {
            tracing::error!(error = %e, path, "reading a state read's record failed");
            Err(Box::new(AppError::internal(&e).into_response()))
        }
    }
}

fn items_of(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The items of merge request `number`, and which are left out.
async fn mr_items(
    state: &AppState,
    parts: &Parts,
    (ns, repo): (&str, &str),
    number: i32,
    omitted: &mut Vec<StateOmitted>,
) -> Result<Vec<StateItem>, Refusal> {
    let base = format!("/api/v1/repos/{ns}/{repo}/merge-requests/{number}");
    let mut out = Vec::new();
    let mr = get(state, parts, &base).await?;
    out.push(StateItem {
        kind: "merge_request",
        record: base.clone(),
        evidence: "observed",
        value: mr.clone(),
    });
    // Who answers for it: a decision when someone took it or accepted a
    // handover, and the rule's outcome otherwise; null while nobody does.
    out.push(StateItem {
        kind: "accountable_person",
        record: base.clone(),
        evidence: "decided",
        value: mr.get("accountable").cloned().unwrap_or(Value::Null),
    });
    let stack = format!("{base}/stack");
    let s = get(state, parts, &stack).await?;
    for e in s
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        out.push(StateItem {
            kind: "change_version",
            record: stack.clone(),
            evidence: "observed",
            value: e,
        });
    }
    if let Some(head) = mr.get("head_oid").and_then(Value::as_str) {
        let path = format!("/api/v1/repos/{ns}/{repo}/commits/{head}/statuses");
        let statuses = items_of(&get(state, parts, &path).await?);
        let failed = statuses.iter().filter(|st| {
            let is_failed = matches!(st["state"].as_str(), Some("failure" | "error"));
            is_failed && st["reporter_kind"] == "slath" && !st["run"].is_null()
        });
        let failed = failed.count();
        for st in statuses {
            out.push(StateItem {
                kind: "status",
                record: path.clone(),
                evidence: if st["evidence"] == "observed" {
                    "observed"
                } else {
                    "reported"
                },
                value: st,
            });
        }
        if failed > 0 {
            let path = format!("/api/v1/repos/{ns}/{repo}/commits/{head}/failed-jobs");
            let first = format!("{path}?limit={IN_AN_ANSWER}");
            let jobs = items_of(&get(state, parts, &first).await?);
            if jobs.len() < failed {
                omitted.push(StateOmitted {
                    kind: "failed_job".to_owned(),
                    merge_request: Some(number),
                    returned: jobs.len(),
                    total: failed,
                    reason: "limit",
                    next: path.clone(),
                });
            }
            for job in jobs {
                out.push(StateItem {
                    kind: "failed_job",
                    record: path.clone(),
                    evidence: "observed",
                    value: job,
                });
            }
        }
    }
    let reviews = format!("{base}/reviews");
    for r in items_of(&get(state, parts, &reviews).await?) {
        let approval = r.get("verdict").and_then(Value::as_str) == Some("approve");
        out.push(StateItem {
            kind: if approval { "approval" } else { "verdict" },
            record: reviews.clone(),
            evidence: "decided",
            value: r,
        });
    }
    let threads = format!("{base}/threads?resolved=false");
    for t in items_of(&get(state, parts, &threads).await?) {
        out.push(StateItem {
            kind: "open_thread",
            record: format!("{base}/threads"),
            evidence: "claimed",
            value: t,
        });
    }
    let instructions = format!("{base}/instructions");
    let i = get(state, parts, &instructions).await?;
    out.push(StateItem {
        kind: "instructions",
        record: instructions,
        evidence: "observed",
        value: i,
    });
    let mergeability = format!("{base}/mergeability");
    let mb = get(state, parts, &mergeability).await?;
    for r in mb
        .get("requirements")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.get("state").and_then(Value::as_str) != Some("met"))
    {
        out.push(StateItem {
            kind: "merge_blocker",
            record: mergeability.clone(),
            evidence: "observed",
            value: r,
        });
    }
    Ok(out)
}

/// A merge request's state in one read: the merge request, its change
/// versions, the statuses on its exact head, why CI jobs failed there,
/// approvals and other verdicts (with `stale`), open threads, the accountable person, and what blocks
/// merging. Each item is
/// what its `record` returns for it, with the same authorization.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/state", tag = "merge requests", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), StateQuery),
    responses((status = 200, body = StateBody), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn get_mr_state(
    State(state): State<AppState>,
    ApiSubject(_s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<StateQuery>,
    parts: Parts,
) -> Response {
    if let Err(r) = check_budget(q.max_bytes.as_ref()) {
        return *r;
    }
    let mut omitted = Vec::new();
    match mr_items(&state, &parts, (&ns, &repo), number, &mut omitted).await {
        Ok(items) => state_body(items, omitted),
        Err(r) => *r,
    }
}

/// A work order's state in one read: its goal (the order itself), its
/// plans, the agent instructions of its target's branch, then the items
/// of each of its merge requests as `…/merge-requests/{n}/state` returns
/// them (instructions already listed aren't repeated).
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/state", tag = "work orders", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), OrderStateQuery),
    responses((status = 200, body = StateBody), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn get_order_state(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<OrderStateQuery>,
    parts: Parts,
) -> Response {
    if let Err(r) = check_budget(q.max_bytes.as_ref()) {
        return *r;
    }
    let path = format!("/api/v1/repos/{ns}/{repo}/work-orders/{number}");
    let order = match get(&state, &parts, &path).await {
        Ok(o) => o,
        Err(r) => return *r,
    };
    let mrs = match state
        .services
        .work_order_mrs(&s, (&ns, &repo), number)
        .await
    {
        Ok(m) => m,
        Err(e) => return AppError::from(e).into_response(),
    };
    let plans_path = format!("{path}/plans");
    let plans = match get(&state, &parts, &plans_path).await {
        Ok(p) => items_of(&p),
        Err(r) => return *r,
    };
    let mut items = vec![StateItem {
        kind: "goal",
        record: path,
        evidence: "claimed",
        value: order,
    }];
    // The newest plan is its author's claim; the approved one a decision.
    if let Some(newest) = plans.last() {
        items.push(StateItem {
            kind: "plan",
            record: plans_path.clone(),
            evidence: "claimed",
            value: newest.clone(),
        });
    }
    if let Some(approved) = plans.iter().rev().find(|p| !p["approved_at"].is_null()) {
        items.push(StateItem {
            kind: "plan_approval",
            record: plans_path,
            evidence: "decided",
            value: approved.clone(),
        });
    }
    // The instructions of the target's branch: a merge request's target
    // branch for a follow-up, the default branch for an issue.
    let target_mr = items[0].value["target"]["merge_request"].as_i64();
    let instructions = match target_mr {
        Some(n) => format!("/api/v1/repos/{ns}/{repo}/merge-requests/{n}/instructions"),
        None => format!("/api/v1/repos/{ns}/{repo}/instructions"),
    };
    match get(&state, &parts, &instructions).await {
        Ok(i) => items.push(StateItem {
            kind: "instructions",
            record: instructions,
            evidence: "observed",
            value: i,
        }),
        Err(r) => return *r,
    }
    let mut omitted = Vec::new();
    for n in mrs {
        match mr_items(&state, &parts, (&ns, &repo), n, &mut omitted).await {
            // The same instructions once, however many merge requests
            // share a target branch.
            Ok(i) => {
                for item in i {
                    let repeated = item.kind == "instructions"
                        && items
                            .iter()
                            .any(|x| x.kind == "instructions" && x.value == item.value);
                    if !repeated {
                        items.push(item);
                    }
                }
            }
            Err(r) => return *r,
        }
    }
    state_body(items, omitted)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/state",
            Access::Resource,
            axum::routing::get(get_mr_state),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/state",
            Access::Resource,
            axum::routing::get(get_order_state),
        )
}
