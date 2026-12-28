// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agent instruction files as they stand on a branch: what an agent should
//! follow, read from where the work lands, never from a merge request's
//! own versions.

use axum::Router;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::ApiSubject;
use super::request::{Json, Query};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// One instruction file.
#[derive(Serialize, ToSchema)]
pub struct InstructionFileBody {
    pub path: String,
    /// `100644`, `100755`, or `120000` (a symbolic link, whose content is
    /// its target).
    pub mode: String,
    pub blob: String,
    /// The file's text; `null` when `omitted` says why.
    pub content: Option<String>,
    /// `too_large` (past `limits.instructions_max_bytes` for all files
    /// together, in path order) or `not_text` (not UTF-8).
    pub omitted: Option<String>,
}

/// Commands that bring back the target branch's instruction files in a
/// checkout of the merge request.
#[derive(Serialize, ToSchema)]
pub struct RestoreBody {
    /// The instruction files the merge request changes (a rename: both).
    pub paths: Vec<String>,
    /// `git restore --source=<commit> --worktree -- <paths>`.
    pub git: String,
    /// `jj restore --from <commit> <paths>`.
    pub jj: String,
}

/// A path class's description: what the repository asks of its files.
#[derive(Serialize, ToSchema)]
pub struct ClassDescriptionBody {
    pub name: String,
    /// Plain text from `.slath/paths.toml`, at most 1 KiB.
    pub description: String,
    /// `true` when the text has a hidden character; left out otherwise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden_characters: bool,
}

/// The descriptions of the path classes the work touches, from the
/// default branch's `.slath/paths.toml`.
#[derive(Serialize, ToSchema)]
pub struct ClassDescriptionsBody {
    /// The default branch's head they come from; `null` while it has none.
    pub commit: Option<String>,
    /// Sorted by name; only classes with a description.
    pub classes: Vec<ClassDescriptionBody>,
}

/// The files of the `instructions` path class on a branch's head.
#[derive(Serialize, ToSchema)]
pub struct InstructionsBody {
    pub branch: String,
    /// The head they were read from; `null` while the branch has none.
    pub commit: Option<String>,
    /// Sorted by path.
    pub files: Vec<InstructionFileBody>,
    /// Whether there were more than `limits.instructions_max_files`.
    pub files_cut: bool,
    /// For a merge request that changes instruction files; else `null`.
    pub restore: Option<RestoreBody>,
    /// The descriptions of the path classes the work touches: for a
    /// merge request, the classes its current revision changes; for a
    /// work order's task token, those its paths may touch; otherwise all.
    pub path_classes: ClassDescriptionsBody,
}

impl From<slath_service::instructions::Instructions> for InstructionsBody {
    fn from(i: slath_service::instructions::Instructions) -> Self {
        Self {
            branch: i.branch,
            commit: i.commit,
            files: i
                .files
                .into_iter()
                .map(|f| InstructionFileBody {
                    path: f.path,
                    mode: f.mode,
                    blob: f.blob,
                    content: f.content,
                    omitted: f.omitted.map(str::to_owned),
                })
                .collect(),
            files_cut: i.files_cut,
            restore: i.restore.map(|r| RestoreBody {
                paths: r.paths,
                git: r.git,
                jj: r.jj,
            }),
            path_classes: ClassDescriptionsBody {
                commit: i.path_classes.commit,
                classes: i
                    .path_classes
                    .classes
                    .into_iter()
                    .map(|c| ClassDescriptionBody {
                        name: c.name,
                        description: c.description,
                        hidden_characters: c.hidden_characters,
                    })
                    .collect(),
            },
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InstructionsQuery {
    /// A branch; the default branch when left out.
    pub branch: Option<String>,
}

/// The agent instruction files on a branch's head (the default branch's
/// when `branch` is left out). A work order's task token reading them is
/// recorded in the order's events.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/instructions", tag = "repos", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), InstructionsQuery),
    responses((status = 200, body = InstructionsBody), (status = 404, body = super::Problem)))]
pub async fn get_instructions(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    Query(q): Query<InstructionsQuery>,
) -> Result<Json<InstructionsBody>, AppError> {
    let i = state
        .services
        .repo_instructions(&s, (&ns, &repo), q.branch.as_deref())
        .await?;
    Ok(Json(i.into()))
}

/// The agent instruction files on a merge request's target branch, never
/// its own versions, with commands that restore them in a checkout when
/// the merge request changes them.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/instructions", tag = "merge requests", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = InstructionsBody), (status = 404, body = super::Problem)))]
pub async fn get_mr_instructions(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<InstructionsBody>, AppError> {
    let i = state
        .services
        .mr_instructions(&s, (&ns, &repo, number))
        .await?;
    Ok(Json(i.into()))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/instructions",
            Access::Resource,
            axum::routing::get(get_instructions),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/instructions",
            Access::Resource,
            axum::routing::get(get_mr_instructions),
        )
}
