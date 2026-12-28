// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Commit statuses: reports on a commit, with their reporter.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use slath_service::statuses::{AnnotationInput, StatusInput};
use utoipa::ToSchema;

use super::request::Json;
use super::{ApiSubject, ApiUser, TextOrigin};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A reported status.
#[derive(Serialize, ToSchema)]
pub struct CommitStatus {
    pub id: String,
    /// Always `true`: this object's text is user-generated.
    pub untrusted_content: bool,
    /// Who wrote it; `code` for Slath's own CI and for the code of a job.
    pub origin: TextOrigin,
    pub commit_oid: String,
    pub context: String,
    /// `pending`, `success`, `failure`, `error`, `skipped` (it didn't have
    /// to run), or `neutral` (it ran and has no verdict).
    pub state: String,
    pub description: Option<String>,
    /// For Slath's own CI, the page of the job.
    pub target_url: Option<String>,
    /// The run of Slath's own CI that reported it, unless it has been
    /// removed.
    pub run: Option<StatusRun>,
    /// Who reported it (a user or bot); `null` once that account is gone,
    /// and without one.
    pub reporter: Option<String>,
    /// `account`, `slath` for Slath's own CI, or `ci_job` for the code of a
    /// job, which reports with the job's token.
    pub reporter_kind: &'static str,
    /// `observed` for Slath's own CI. Otherwise `reported`: Slath knows who
    /// reported it, not that the check ran.
    pub evidence: &'static str,
    pub created_at: String,
    /// Its line annotations (findings), in the order reported.
    pub annotations: Vec<StatusAnnotation>,
    /// The targets of a build tool that the commit affects, in the tool's
    /// names. Reported, never observed: Slath doesn't check them. `null` if
    /// the status says nothing about them.
    pub affected_targets: Option<Vec<String>>,
}

/// Where a status of Slath's own CI comes from.
#[derive(Serialize, ToSchema)]
pub struct StatusRun {
    pub number: i32,
    /// The `id` of the job in the run. Its log is
    /// `…/runs/{number}/jobs/{job}/log.txt`. `null` if the workflow or a
    /// job couldn't start.
    pub job: Option<String>,
}

/// A line annotation (finding) of a status. Its message is plain text
/// from the reporter.
#[derive(Serialize, ToSchema)]
pub struct StatusAnnotation {
    pub path: String,
    pub line_start: i32,
    pub line_end: i32,
    /// `notice`, `warning`, or `failure`.
    pub severity: String,
    /// `correctness`, `security`, `tests`, `dependencies`, `scope`,
    /// `maintainability`, `docs`, or `other`.
    pub category: String,
    pub message: String,
}

impl From<slath_db::statuses::Status> for CommitStatus {
    fn from(s: slath_db::statuses::Status) -> Self {
        Self {
            untrusted_content: true,
            origin: if s.is_ci || s.is_by_job {
                TextOrigin::Code
            } else {
                s.origin.into()
            },
            id: s.id.to_string(),
            commit_oid: s.commit_oid,
            context: s.context,
            state: s.state,
            description: s.description,
            target_url: s.target_url,
            run: s.run.map(|run| StatusRun {
                number: run.number,
                job: run.job,
            }),
            reporter: s.reporter,
            reporter_kind: match (s.is_ci, s.is_by_job) {
                (true, _) => "slath",
                (_, true) => "ci_job",
                _ => "account",
            },
            evidence: if s.is_ci { "observed" } else { "reported" },
            affected_targets: s.affected_targets,
            created_at: crate::ui::Time::from(s.created_at).iso,
            annotations: s
                .annotations
                .into_iter()
                .map(|a| StatusAnnotation {
                    path: a.path,
                    line_start: a.line_start,
                    line_end: a.line_end,
                    severity: a.severity,
                    category: a.category,
                    message: a.message,
                })
                .collect(),
        }
    }
}

/// Statuses of a repository's commit, those of Slath's own CI with a link.
pub fn linked(
    state: &AppState,
    (ns, repo): (&str, &str),
    list: Vec<slath_db::statuses::Status>,
) -> Vec<CommitStatus> {
    let origin = state.config.server.public_url.origin();
    let base = format!("{}/{ns}/{repo}", origin.trim_end_matches('/'));
    let list = list.into_iter().map(|mut status| {
        if let Some(run) = &status.run {
            status.target_url = Some(format!("{base}{}", run.path()));
        }
        status.into()
    });
    list.collect()
}

/// Every field is optional in the JSON so that authorization runs before
/// validation.
#[derive(Deserialize, ToSchema)]
pub struct NewStatus {
    /// `pending`, `success`, `failure`, `error`, `skipped` (it didn't have
    /// to run), or `neutral` (it ran and has no verdict).
    #[serde(default)]
    pub state: String,
    /// Up to 100 letters, digits, spaces, and `. _ / : -`.
    #[serde(default)]
    pub context: String,
    pub description: Option<String>,
    /// An `https://` URL (`http://` only for localhost).
    pub target_url: Option<String>,
    /// Line annotations (findings), at most `limits.status_annotations`
    /// (50 by default). Merge requests whose revision head is this commit
    /// show them as threads.
    #[serde(default)]
    pub annotations: Vec<NewAnnotation>,
    /// The targets of a build tool that the commit affects, such as
    /// `//web:app`: at most `limits.status_targets` (500 by default) names
    /// of up to 200 characters. An empty list says that nothing is affected.
    pub affected_targets: Option<Vec<String>>,
}

/// A line annotation to report.
#[derive(Deserialize, ToSchema)]
pub struct NewAnnotation {
    /// A file of the commit, relative to its root.
    #[serde(default)]
    pub path: String,
    /// The first line, from 1.
    pub line_start: Option<i32>,
    /// The last line (default `line_start`); at most 500 lines in all.
    pub line_end: Option<i32>,
    /// `notice`, `warning`, or `failure`.
    #[serde(default)]
    pub severity: String,
    /// `correctness`, `security`, `tests`, `dependencies`, `scope`,
    /// `maintainability`, `docs`, or `other` (default).
    pub category: Option<String>,
    /// Plain text, up to `limits.status_annotation_max_bytes` (4 KiB).
    #[serde(default)]
    pub message: String,
}

/// Reports a status on a commit (scope `statuses:write`). The latest
/// status per context wins.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/statuses/{oid}", tag = "statuses", security(("token" = ["statuses:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path)), request_body = NewStatus,
    responses((status = 201, body = CommitStatus), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_status(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, oid)): Path<(String, String, String)>,
    Json(b): Json<NewStatus>,
) -> Result<(StatusCode, Json<CommitStatus>), AppError> {
    let st = state
        .services
        .report_status(
            &s,
            (&ns, &repo),
            &oid,
            &StatusInput {
                state: b.state,
                context: b.context,
                description: b.description,
                target_url: b.target_url,
                affected_targets: b.affected_targets,
                annotations: b
                    .annotations
                    .into_iter()
                    .map(|a| AnnotationInput {
                        path: a.path,
                        line_start: a.line_start,
                        line_end: a.line_end,
                        severity: a.severity,
                        category: a.category,
                        message: a.message,
                    })
                    .collect(),
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(st.into())))
}

/// The latest status of each context on a commit.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/commits/{oid}/statuses", tag = "statuses", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("oid" = String, Path)),
    responses((status = 200, body = Vec<CommitStatus>), (status = 404, body = super::Problem)))]
pub async fn list_statuses(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, oid)): Path<(String, String, String)>,
) -> Result<Json<Vec<CommitStatus>>, AppError> {
    let list = state
        .services
        .commit_statuses(&s, (&ns, &repo), &oid)
        .await?;
    Ok(Json(linked(&state, (&ns, &repo), list)))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/statuses/{oid}",
            Access::Resource,
            post(create_status),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/commits/{oid}/statuses",
            Access::Resource,
            get(list_statuses),
        )
}
