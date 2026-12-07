// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/projects`: the projects of a repository as its
//! default branch defines them.

use axum::extract::{Path, State};
use axum::{Json, Router};
use serde::Serialize;
use utoipa::ToSchema;

use super::ApiSubject;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A project: a named directory of the repository.
#[derive(Serialize, ToSchema)]
pub struct ProjectBody {
    pub name: String,
    /// Its directory from the repository's root.
    pub root: String,
    /// From `.slath/projects.toml` on the default branch.
    pub description: Option<String>,
    /// Labels a new issue for the project starts with.
    pub labels: Vec<String>,
    /// The workspace it was detected from (`cargo`, `pnpm`, `uv`, `go`);
    /// null for a project of `.slath/projects.toml`.
    pub detected: Option<String>,
    /// The owners of its root's directory in the owner files.
    pub owners: Vec<String>,
}

/// An error or notice about the projects, with the project it's about.
#[derive(Serialize, ToSchema)]
pub struct ProjectIssueBody {
    pub project: Option<String>,
    pub message: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProjectsBody {
    /// By name.
    pub projects: Vec<ProjectBody>,
    /// Entries that don't apply, and why.
    pub errors: Vec<ProjectIssueBody>,
    /// What's worth knowing but changes nothing: nested roots, roots that
    /// don't exist yet, unknown labels.
    pub notices: Vec<ProjectIssueBody>,
    /// Whether the default branch has `.slath/projects.toml`.
    pub has_file: bool,
}

pub(crate) fn project_body(v: slath_service::projects::ProjectView) -> ProjectBody {
    ProjectBody {
        name: v.project.name,
        root: v.project.root,
        description: v.project.description,
        labels: v.project.labels,
        detected: v.project.detected.map(|d| d.as_str().to_owned()),
        owners: v.owners,
    }
}

fn issues(list: Vec<slath_core::projects::Issue>) -> Vec<ProjectIssueBody> {
    list.into_iter()
        .map(|i| ProjectIssueBody {
            project: i.project,
            message: i.message,
        })
        .collect()
}

/// The repository's projects as its default branch defines them, with the
/// errors and notices of `.slath/projects.toml` and the workspace
/// manifests.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/projects", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = ProjectsBody), (status = 404, body = super::Problem)))]
pub async fn list_projects(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<ProjectsBody>, AppError> {
    let v = state.services.repo_projects(&s, &ns, &repo).await?;
    Ok(Json(ProjectsBody {
        projects: v.projects.into_iter().map(project_body).collect(),
        errors: issues(v.errors),
        notices: issues(v.notices),
        has_file: v.has_file,
    }))
}

/// A project with the newest commits of the default branch in its root
/// and its open work.
#[derive(Serialize, ToSchema)]
pub struct ProjectDetailBody {
    #[serde(flatten)]
    pub project: ProjectBody,
    /// The newest commits (at most 10) of the default branch that touch
    /// the project's root.
    pub recent_commits: Vec<ProjectCommitBody>,
    /// Open merge requests whose current revision touches the project.
    pub open_merge_requests: ProjectMergeRequestsBody,
    /// Open issues naming the project; null while the repository's issues
    /// are off.
    pub open_issues: Option<ProjectIssuesBody>,
}

/// How many open merge requests touch a project, by readiness, and the
/// first 10 in the list's order (by readiness, newest first).
#[derive(Serialize, ToSchema)]
pub struct ProjectMergeRequestsBody {
    pub count: i64,
    pub ready: i64,
    pub blocking: i64,
    pub waiting: i64,
    /// Whose readiness isn't computed yet.
    pub not_computed: i64,
    pub items: Vec<ProjectItemBody>,
}

/// How many open issues name a project, and the first 10, newest first.
#[derive(Serialize, ToSchema)]
pub struct ProjectIssuesBody {
    pub count: i64,
    pub items: Vec<ProjectItemBody>,
}

/// A merge request or issue of a project.
#[derive(Serialize, ToSchema)]
pub struct ProjectItemBody {
    /// Always true: the title is user text.
    pub untrusted_content: bool,
    /// Who wrote the title.
    pub origin: super::TextOrigin,
    pub number: i32,
    pub title: String,
    /// For merge requests: the readiness's tone (`done`, `blocking`,
    /// `waiting`) and headline, null while not computed.
    pub readiness: Option<ReadinessToneBody>,
}

#[derive(Serialize, ToSchema)]
pub struct ReadinessToneBody {
    pub tone: String,
    pub headline: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProjectCommitBody {
    pub id: String,
    pub subject: String,
    pub author_name: String,
    /// Unix seconds.
    pub author_time: i64,
}

/// One project of the repository; 404 for a name that isn't a project on
/// the default branch now.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/projects/{name}", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("name" = String, Path)),
    responses((status = 200, body = ProjectDetailBody), (status = 404, body = super::Problem)))]
pub async fn get_project(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<Json<ProjectDetailBody>, AppError> {
    let p = state.services.repo_project(&s, &ns, &repo, &name).await?;
    let w = p.work;
    Ok(Json(ProjectDetailBody {
        open_merge_requests: ProjectMergeRequestsBody {
            count: w.readiness.total(),
            ready: w.readiness.ready,
            blocking: w.readiness.blocking,
            waiting: w.readiness.waiting,
            not_computed: w.readiness.unknown,
            items: w
                .merge_requests
                .into_iter()
                .map(|(m, r)| ProjectItemBody {
                    untrusted_content: true,
                    origin: m.origin.into(),
                    number: m.number,
                    title: m.title,
                    readiness: r.map(|r| ReadinessToneBody {
                        tone: r.tone,
                        headline: r.headline,
                    }),
                })
                .collect(),
        },
        open_issues: w.issues.map(|items| ProjectIssuesBody {
            count: w.open_issues,
            items: items
                .into_iter()
                .map(|i| ProjectItemBody {
                    untrusted_content: true,
                    origin: i.origin.into(),
                    number: i.number,
                    title: i.title,
                    readiness: None,
                })
                .collect(),
        }),
        project: project_body(p.view),
        recent_commits: p
            .commits
            .into_iter()
            .map(|c| ProjectCommitBody {
                id: c.oid.as_str().to_owned(),
                subject: c.subject,
                author_name: c.author_name,
                author_time: c.author_time,
            })
            .collect(),
    }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/projects",
            Access::Resource,
            get(list_projects),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/projects/{name}",
            Access::Resource,
            get(get_project),
        )
}
