// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/merge-queue` and `…/merge-requests/{number}/queue`:
//! changes that land one after the other, each tested as it lands.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use slath_service::merge::MergeInput;
use slath_service::merge_queue::Queued;
use utoipa::{IntoParams, ToSchema};

use super::merge_requests::{MergeBody, MergeRequest, render};
use super::request::{Json, Query};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A merge request's place in the merge queue of its target.
#[derive(Serialize, ToSchema)]
pub struct QueueEntry {
    /// From 1.
    pub position: usize,
    /// How many wait in all.
    pub length: usize,
    /// `testing`, `blocked` (it can't be tested before one ahead has landed
    /// or left; `waits_for` says why), or `waiting`.
    pub state: String,
    pub waits_for: Option<String>,
    /// The commit that's tested, once there is one. It's what the branch
    /// points to if it lands, unless other lanes have landed meanwhile;
    /// `refs/merge-requests/<number>/queued` has it.
    pub candidate_oid: Option<String>,
    /// The only head that lands.
    pub head_oid: String,
    pub strategy: String,
    /// Only the stack's changes up to this one land.
    pub upto_change: Option<String>,
    pub added_at: String,
    /// If changes to different projects don't wait for each other there,
    /// what this one has in common with others; null otherwise, and right
    /// after it was added.
    pub lanes: Option<QueueLanes>,
    /// The merge requests that are tested together as `candidate_oid`, by
    /// number and in their order; empty if this is the only one. They land
    /// together.
    pub batch: Vec<i32>,
    /// A batch with this one has failed or had no result in time, so it's
    /// tested in smaller ones until the cause is found.
    pub split: bool,
}

/// The lanes of a merge queue that an entry is in: one per project that it
/// touches.
#[derive(Serialize, ToSchema)]
pub struct QueueLanes {
    /// It touches files outside every project, or that isn't known: it's in
    /// all lanes.
    pub all: bool,
    pub projects: Vec<String>,
    /// How many affected targets a build tool has reported for it, if the
    /// branch rule counts them. They're a claim, not observed by Slath.
    pub targets: usize,
    /// The merge requests that it waits for, by number: the earlier ones in
    /// one of its lanes, and those that they wait for. All others don't
    /// matter to it.
    pub behind: Vec<i32>,
}

impl From<Queued> for QueueEntry {
    fn from(q: Queued) -> Self {
        let state = q.state().to_owned();
        Self {
            position: q.position,
            length: q.length,
            state,
            waits_for: q.entry.waits_for,
            batch: q.batch,
            split: q.entry.part.is_some(),
            candidate_oid: q.candidate,
            head_oid: q.entry.head_oid,
            strategy: q.entry.strategy,
            upto_change: q.entry.upto_change,
            added_at: crate::ui::Time::from(q.entry.added_at).iso,
            lanes: q.lanes.map(|lanes| QueueLanes {
                all: lanes.all,
                projects: lanes.projects,
                targets: lanes.targets,
                behind: lanes.behind,
            }),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct QueuedMergeRequest {
    pub number: i32,
    /// Always `true`: the title is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it.
    pub origin: super::TextOrigin,
    pub title: String,
    /// `None` for deleted accounts.
    pub author: Option<String>,
    /// It lands as this account.
    pub added_by: String,
    pub queue: QueueEntry,
}

/// The merge queue of a branch.
#[derive(Serialize, ToSchema)]
pub struct MergeQueue {
    pub branch: String,
    /// How many minutes an entry may wait for its checks; null if changes
    /// don't land on this branch through a queue.
    pub minutes: Option<i32>,
    /// How many wait in all.
    pub length: usize,
    /// The first of them (at most `limits.api_page_max`), next to land first.
    pub entries: Vec<QueuedMergeRequest>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QueueQuery {
    /// Default: the default branch.
    pub branch: Option<String>,
}

/// Who waits to land on a branch.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-queue", tag = "merge requests", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), QueueQuery),
    responses((status = 200, body = MergeQueue), (status = 404, body = super::Problem)))]
pub async fn get_merge_queue(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<QueueQuery>,
) -> Result<Json<MergeQueue>, AppError> {
    let queue = state
        .services
        .merge_queue(&s, (&ns, &repo), q.branch.as_deref())
        .await?;
    let entries = queue.entries.into_iter();
    let entries = entries.map(|(queued, m)| QueuedMergeRequest {
        number: m.number,
        untrusted_content: true,
        origin: m.origin.into(),
        title: m.title,
        author: m.author,
        added_by: m.added_by,
        queue: queued.into(),
    });
    Ok(Json(MergeQueue {
        branch: queue.branch,
        minutes: queue.minutes,
        length: queue.length,
        entries: entries.collect(),
    }))
}

/// Adds the merge request to the merge queue of its target (`mr.merge`): it
/// lands as you once its checks have passed on the commit that the branch
/// would then point to. It has to meet the same requirements as for merging,
/// except being up to date. 409 when its head isn't `expected_head_oid`, a
/// requirement isn't met, or the target has no queue.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/queue", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = MergeBody,
    responses((status = 200, body = MergeRequest), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn queue_mr(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(b): Json<MergeBody>,
) -> Result<Json<MergeRequest>, AppError> {
    let input = MergeInput::from(b);
    let m = state
        .services
        .queue_mr(&s, (&ns, &repo, number), &input)
        .await?;
    Ok(Json(render(&state, &s, &ns, &repo, m).await?))
}

/// Takes the merge request out of its merge queue: whoever added it, or
/// anyone who may merge it.
#[utoipa::path(delete, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/queue", tag = "merge requests", security(("token" = ["mrs:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 204), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn unqueue_mr(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<StatusCode, AppError> {
    state.services.unqueue_mr(&s, (&ns, &repo, number)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-queue",
            Access::Resource,
            get(get_merge_queue),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/queue",
            Access::Resource,
            post(queue_mr).delete(unqueue_mr),
        )
}
