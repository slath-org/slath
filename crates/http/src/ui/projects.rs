// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Projects tab of a repository: its projects as the default branch
//! defines them, with what's wrong in `.slath/projects.toml`.

use askama::Template;
use axum::Router;
use axum::extract::{Path, State};
use axum::response::Response;
use slath_core::authz::Action;
use slath_core::projects::Issue;

use super::browse::{Readme, render_readme};
use super::repos::RepoHeader;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// One project as the list shows it.
pub(crate) struct ProjectRow {
    pub name: String,
    pub root: String,
    /// "detected from Cargo.toml", for detected projects.
    pub detected: Option<String>,
    /// With hidden characters revealed.
    pub description: Option<String>,
    pub owners: Vec<String>,
}

/// "detected from Cargo.toml".
pub(crate) fn detected_label(d: slath_core::projects::Detected) -> String {
    format!("detected from {}", d.workspace_file())
}

impl ProjectRow {
    pub(crate) fn new(v: slath_service::projects::ProjectView) -> Self {
        Self {
            detected: v.project.detected.map(detected_label),
            description: v
                .project
                .description
                .as_deref()
                .map(|d| slath_markup::reveal_hidden(d).into_owned()),
            name: v.project.name,
            root: v.project.root,
            owners: v.owners,
        }
    }
}

#[derive(Template)]
#[template(path = "repo/projects.html")]
struct ProjectsPage {
    ctx: PageCtx,
    header: RepoHeader,
    default_branch: String,
    /// The file on the default branch, if it's there.
    file_href: Option<String>,
    rows: Vec<ProjectRow>,
    errors: Vec<Issue>,
    notices: Vec<Issue>,
}

async fn projects_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = state
        .services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let v = state
        .services
        .repo_projects(&subject, &a.repo.namespace, &a.repo.name)
        .await?;
    let file_href = v.has_file.then(|| {
        format!(
            "/{}/{}/blob/{}/{}",
            a.repo.namespace,
            a.repo.name,
            a.repo.default_branch,
            slath_core::projects::FILE
        )
    });
    Ok(render(&ProjectsPage {
        header: RepoHeader::load(&state, &a, &subject, "projects").await,
        ctx,
        default_branch: a.repo.default_branch.clone(),
        file_href,
        rows: v.projects.into_iter().map(ProjectRow::new).collect(),
        errors: v.errors,
        notices: v.notices,
    }))
}

/// A commit of a project's page.
struct CommitRow {
    oid: String,
    short: String,
    subject: String,
    author: String,
    time: Time,
}

#[derive(Template)]
#[template(path = "repo/project.html")]
struct ProjectPage {
    ctx: PageCtx,
    header: RepoHeader,
    default_branch: String,
    project: ProjectRow,
    labels: Vec<String>,
    commits: Vec<CommitRow>,
    readme: Option<Readme>,
}

async fn project_page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo, name)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let subject = session.subject();
    let a = state
        .services
        .repo_access(&subject, &ns, &repo, Action::RepoRead)
        .await?;
    let p = state
        .services
        .repo_project(&subject, &a.repo.namespace, &a.repo.name, &name)
        .await?;
    let limit = state.config.limits.render_max_file_bytes.as_usize();
    let readme = match p.readme {
        Some((name, data)) if data.len() <= limit => render_readme(&state, name, &data).await,
        _ => None,
    };
    Ok(render(&ProjectPage {
        header: RepoHeader::load(&state, &a, &subject, "projects").await,
        ctx,
        default_branch: p.default_branch,
        labels: p.view.project.labels.clone(),
        project: ProjectRow::new(p.view),
        commits: p
            .commits
            .into_iter()
            .map(|c| CommitRow {
                short: c.oid.as_str().chars().take(8).collect(),
                oid: c.oid.as_str().to_owned(),
                subject: slath_markup::reveal_hidden(&c.subject).into_owned(),
                author: c.author_name,
                time: super::browse::time(c.author_time),
            })
            .collect(),
        readme,
    }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::get;
    Router::new()
        .route_as(
            "/{ns}/{repo}/projects",
            Access::Resource,
            get(projects_page),
        )
        .route_as(
            "/{ns}/{repo}/projects/{name}",
            Access::Resource,
            get(project_page),
        )
}
