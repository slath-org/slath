// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/ci`: CI workflows.

use axum::Router;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use slath_service::workflows::CheckedWorkflow;
use slath_workflow::Severity;
use utoipa::ToSchema;

use super::ApiUser;
use super::request::Json;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Deserialize, ToSchema)]
pub struct CheckWorkflowsBody {
    /// At most 50.
    pub files: Vec<WorkflowFileBody>,
}

#[derive(Deserialize, ToSchema)]
pub struct WorkflowFileBody {
    /// Only repeated in the answer; the file needn't exist.
    pub path: String,
    /// The file's text, at most 512 KiB.
    pub content: String,
}

/// The same as `slath ci lint --output json`, but without `fixed`.
#[derive(Serialize, ToSchema)]
pub struct CheckedWorkflows {
    /// Whether no file has an error. Warnings don't count.
    pub ok: bool,
    /// In the order they were given.
    pub files: Vec<CheckedWorkflowFile>,
}

#[derive(Serialize, ToSchema)]
pub struct CheckedWorkflowFile {
    pub path: String,
    /// In the order of the file; the first 200, and then one that says
    /// that there are more.
    pub problems: Vec<WorkflowProblem>,
}

#[derive(Serialize, ToSchema)]
pub struct WorkflowProblem {
    /// From 1.
    pub line: usize,
    /// In characters, from 1.
    pub column: usize,
    pub severity: WorkflowProblemSeverity,
    /// It may quote the file.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowProblemSeverity {
    /// The workflow doesn't run.
    Error,
    /// It runs, but probably not as meant.
    Warning,
}

impl From<CheckedWorkflow> for CheckedWorkflowFile {
    fn from(file: CheckedWorkflow) -> Self {
        let problem = |problem: slath_workflow::Problem| WorkflowProblem {
            line: problem.at.line,
            column: problem.at.column,
            severity: match problem.severity {
                Severity::Error => WorkflowProblemSeverity::Error,
                Severity::Warning => WorkflowProblemSeverity::Warning,
            },
            message: problem.message,
        };
        Self {
            path: file.path,
            problems: file.problems.into_iter().map(problem).collect(),
        }
    }
}

/// Checks CI workflow files before you commit them: every key, expression,
/// and action Slath doesn't support or considers unsafe, with its place.
/// The files are sent in the request; nothing is stored or run. Unlike
/// `slath ci lint`, this knows the instance's settings.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/ci/lint", tag = "ci", security(("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = CheckWorkflowsBody,
    responses((status = 200, body = CheckedWorkflows), (status = 401, body = super::Problem), (status = 404, body = super::Problem), (status = 413, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn check_workflows(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(body): Json<CheckWorkflowsBody>,
) -> Result<Json<CheckedWorkflows>, AppError> {
    let files = body.files.into_iter().map(|f| (f.path, f.content));
    let checked = state
        .services
        .check_workflows(&s, &ns, &repo, files.collect())
        .await?;
    let files: Vec<CheckedWorkflowFile> = checked.into_iter().map(Into::into).collect();
    let mut problems = files.iter().flat_map(|file| &file.problems);
    Ok(Json(CheckedWorkflows {
        ok: problems.all(|p| p.severity != WorkflowProblemSeverity::Error),
        files,
    }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::post;
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/ci/lint",
        Access::Resource,
        post(check_workflows),
    )
}
