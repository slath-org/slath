// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET …/merge-requests/{n}/iteration`: one call per round of an author
//! or agent, made of what the individual endpoints return.

use axum::Router;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::ApiSubject;
use super::ci_changes::CiWorkflowChange;
use super::ci_failures::CiFailedJob;
use super::ci_runs::CiOpenRun;
use super::merge_requests::MergeabilityBody;
use super::mr_revisions::RevisionBody;
use super::mr_threads::ThreadBody;
use super::request::{Json, Query};
use super::statuses::{CommitStatus, linked};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// The revision interdiff since an earlier revision.
#[derive(Serialize, ToSchema)]
pub struct IterationInterdiff {
    pub from: i32,
    pub to: i32,
    /// What `GET …/interdiff?from=&to=` serves (`git range-diff`); `null`
    /// past `limits.iteration_interdiff_max_bytes` (1 MiB).
    pub text: Option<String>,
    pub too_large: bool,
}

/// What the next round needs.
#[derive(Serialize, ToSchema)]
pub struct IterationBody {
    /// Changes with what's in the answer, but not with how far a run or a
    /// merge queue is, or how long a run may still take. Send it with `wait` for the next answer.
    pub version: String,
    /// `open`, `merged`, or `closed`, so that whoever waits knows when
    /// there's nothing left to do.
    pub state: String,
    /// The current revision, as the last item of `…/revisions`; `null`
    /// before the first one. Everything else refers to its head.
    pub revision: Option<RevisionBody>,
    /// With `since`: what changed from that revision to the current one.
    /// `null` without `since`, when it's the current revision, or when a
    /// revision has no merge base.
    pub interdiff: Option<IterationInterdiff>,
    /// The latest status of each required context on the head, as
    /// `…/commits/{oid}/statuses` returns it, when it's `failure` or
    /// `error`. Its description, target URL, and annotations say what
    /// failed.
    pub failing_checks: Vec<CommitStatus>,
    /// Why jobs of Slath's own CI failed on the head, whether or not a
    /// check is required, as `…/commits/{oid}/failed-jobs` returns them;
    /// at most ten.
    pub failed_jobs: Vec<CiFailedJob>,
    /// The runs of Slath's CI on the head that haven't ended, at most 20.
    /// Their estimates say about when they end.
    pub open_runs: Vec<CiOpenRun>,
    /// What the merge request changes in the workflows of Slath's CI, as
    /// `…/ci-changes` returns it, without the jobs and triggers that stay
    /// the same.
    pub ci_changes: Vec<CiWorkflowChange>,
    /// The unresolved threads, as `…/threads?resolved=false` returns them.
    pub threads: Vec<ThreadBody>,
    /// As `…/mergeability` returns it.
    pub mergeability: MergeabilityBody,
    /// Its place in the merge queue of its target, as the merge request has
    /// it. `null` if it isn't in there, so also once it has landed.
    pub queue: Option<super::merge_queue::QueueEntry>,
    /// The work order the merge request belongs to (its source is a branch
    /// under `wo/<n>/`), as `…/work-orders/{n}` returns it; else `null`.
    pub work_order: Option<super::work_orders::OrderBody>,
    /// The agent instruction files on the target branch, as
    /// `…/merge-requests/{n}/instructions` returns them.
    pub instructions: super::instructions::InstructionsBody,
    /// With `scope_tree=true`: the files of the head in the scope of the
    /// merge request's work order, as `…/work-orders/{k}/tree?ref=<head>`
    /// returns them; `null` for a merge request of no order or before its
    /// first revision. Absent without the parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<super::work_orders::ScopeTreeBody>)]
    pub scope_tree: Option<Option<super::work_orders::ScopeTreeBody>>,
    /// What was left out, each with the endpoint that returns all of it;
    /// `[]` when nothing was.
    pub omitted: Vec<Omitted>,
}

/// A part of an agent read that was left out.
#[derive(Serialize, ToSchema)]
pub struct Omitted {
    /// `failing_checks`, `failed_jobs`, `threads`, `ci_changes`,
    /// `interdiff`, or `scope_tree` in the iteration; an item kind in the state reads.
    pub section: String,
    /// How many items were returned (lists only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returned: Option<usize>,
    /// How many there are (lists only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    /// `budget` (cut to fit `max_bytes`) or `limit` (past an instance
    /// limit, such as the interdiff's).
    pub reason: &'static str,
    /// The API path that returns the whole part.
    pub next: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct IterationQuery {
    /// The revision you last worked on; adds the interdiff since then.
    pub since: Option<i32>,
    /// The most bytes the response may have (at least 1024). The
    /// revision, open runs, mergeability, queue, work order, and instructions are never cut;
    /// failing checks, failed jobs, threads, CI changes, then the interdiff fill what's left,
    /// by whole items, and `omitted` lists what was cut.
    #[param(value_type = Option<u64>, minimum = 1024)]
    pub max_bytes: Option<String>,
    /// Adds `scope_tree`: the head's files in the work order's path scope
    /// (filled after the interdiff under `max_bytes`).
    #[serde(default)]
    pub scope_tree: bool,
    /// Answers as soon as `version` changes, or after so many seconds
    /// (`limits.agent_wait` at most) with what there is. Needs a token.
    #[param(value_type = Option<u64>, minimum = 1)]
    pub wait: Option<String>,
    /// With `wait`: the `version` of your last answer. If it's outdated
    /// already, the answer comes at once, so you miss nothing.
    pub version: Option<String>,
}

/// The current revision, the interdiff since `since`, failing required
/// checks, why CI jobs failed, what changes in CI, unresolved threads, mergeability, and the target branch's agent
/// instructions, in one call. 422 when
/// `since` isn't a revision of the merge request.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/iteration", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), IterationQuery),
    responses((status = 200, body = IterationBody), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn get_iteration(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<IterationQuery>,
) -> Result<Json<IterationBody>, AppError> {
    super::budget::max_bytes(q.max_bytes.map(|v| format!("max_bytes={v}")).as_deref())?;
    let it = state
        .services
        .mr_iteration(&s, (&ns, &repo, number), q.since, q.scope_tree)
        .await?;
    let api = format!("/api/v1/repos/{ns}/{repo}");
    let base = format!("{api}/merge-requests/{number}");
    let mut omitted: Vec<Omitted> = it
        .interdiff
        .as_ref()
        .filter(|d| d.too_large)
        .map(|d| Omitted {
            section: "interdiff".to_owned(),
            returned: None,
            total: None,
            reason: "limit",
            next: format!("{base}/interdiff?from={}", d.from),
        })
        .into_iter()
        .collect();
    let (failed_jobs, failed) = it.failed_jobs;
    if let Some(r) = it.revision.as_ref().filter(|_| failed_jobs.len() < failed) {
        omitted.push(Omitted {
            section: "failed_jobs".to_owned(),
            returned: Some(failed_jobs.len()),
            total: Some(failed),
            reason: "limit",
            next: format!("{api}/commits/{}/failed-jobs", r.head_oid),
        });
    }
    let failed_jobs = failed_jobs.into_iter();
    let ci_changes = it.ci_changes.workflows.iter();
    let ci_changes = ci_changes.map(CiWorkflowChange::only_changes);
    if let (Some(t), Some(o)) = (&it.scope_tree, &it.work_order)
        && t.cut
    {
        omitted.push(Omitted {
            section: "scope_tree".to_owned(),
            returned: Some(t.paths.len()),
            total: Some(t.total),
            reason: "limit",
            next: format!(
                "/api/v1/repos/{ns}/{repo}/work-orders/{}/tree?ref={}",
                o.order.number, t.commit
            ),
        });
    }
    let scope_tree = q.scope_tree.then(|| {
        it.scope_tree
            .map(|t| super::work_orders::ScopeTreeBody::new(t.commit.clone(), t))
    });
    Ok(Json(IterationBody {
        // The layer for waits fills it in, once the answer is complete.
        version: String::new(),
        state: it.state,
        revision: it.revision.map(Into::into),
        interdiff: it.interdiff.map(|d| IterationInterdiff {
            from: d.from,
            to: d.to,
            text: d.text,
            too_large: d.too_large,
        }),
        failing_checks: linked(&state, (&ns, &repo), it.failing_checks),
        failed_jobs: failed_jobs.map(|job| CiFailedJob::new(&api, job)).collect(),
        ci_changes: ci_changes.collect(),
        open_runs: it.open_runs.into_iter().map(Into::into).collect(),
        threads: it.threads.into_iter().map(Into::into).collect(),
        mergeability: it.mergeability.into(),
        queue: it.queue.map(Into::into),
        work_order: it.work_order.map(Into::into),
        instructions: it.instructions.into(),
        scope_tree,
        omitted,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/iteration",
        Access::Resource,
        axum::routing::get(get_iteration),
    )
}
