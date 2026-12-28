// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/templates`: what new issues and merge requests start
//! from, as the repository's default branch has it.

use axum::Router;
use axum::extract::{Path, State};
use serde::Serialize;
use slath_core::authz::Action;
use slath_service::templates::{IssueTemplate, Mistake};
use utoipa::ToSchema;

use super::ApiSubject;
use super::request::Json;
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// What a new issue can start from.
#[derive(Serialize, ToSchema)]
pub struct IssueTemplateBody {
    /// The name of its file without `.md`; `template` when opening an issue.
    pub id: String,
    pub name: String,
    pub about: String,
    /// What the title starts with.
    pub title: String,
    /// The description to fill in, Markdown.
    pub body: String,
    /// Set by Slath if the author may set them.
    pub labels: Vec<String>,
    /// Set by Slath if the author may set them.
    pub assignees: Vec<String>,
}

/// Another place to go instead of opening an issue.
#[derive(Serialize, ToSchema)]
pub struct ContactLinkBody {
    pub name: String,
    pub about: String,
    pub url: String,
}

/// Something in a template's file that doesn't work as written.
#[derive(Serialize, ToSchema)]
pub struct TemplateProblemBody {
    /// The path of the file on the default branch.
    pub file: String,
    pub line: Option<usize>,
    pub message: String,
    /// Whether the file isn't used because of it.
    pub fatal: bool,
}

#[derive(Serialize, ToSchema)]
pub struct TemplatesBody {
    /// Always true: the texts are from the repository.
    pub untrusted_content: bool,
    /// Someone with write access has put them on the default branch.
    pub origin: super::TextOrigin,
    /// By file name.
    pub issues: Vec<IssueTemplateBody>,
    /// Whether the page for new issues offers a blank one. The API takes
    /// any issue.
    pub blank_issues: bool,
    pub links: Vec<ContactLinkBody>,
    /// The description to fill in for a merge request, Markdown; null if
    /// there's no template.
    pub merge_request: Option<String>,
    /// What's wrong with the files; empty for those who can't push.
    pub problems: Vec<TemplateProblemBody>,
}

fn issue_body(template: &IssueTemplate) -> IssueTemplateBody {
    let template = template.clone();
    IssueTemplateBody {
        id: template.id,
        name: template.name,
        about: template.about,
        title: template.title,
        body: template.body,
        labels: template.labels,
        assignees: template.assignees,
    }
}

fn problem_body(mistake: Mistake) -> TemplateProblemBody {
    TemplateProblemBody {
        file: mistake.file,
        line: mistake.line,
        message: mistake.message,
        fatal: mistake.is_fatal,
    }
}

/// The templates for issues and merge requests on the default branch.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/templates", tag = "repos", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path)),
    responses((status = 200, body = TemplatesBody), (status = 404, body = super::Problem)))]
pub async fn get_templates(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
) -> Result<Json<TemplatesBody>, AppError> {
    let services = &state.services;
    let a = services
        .repo_access(&s, &ns, &repo, Action::RepoRead)
        .await?;
    let found = services.templates(&a).await?;
    let problems = services.template_mistakes(&s, &a, &found).await?;
    let server = &state.config.server.public_url;
    let links = found.config.links.iter().map(|link| ContactLinkBody {
        name: link.name.clone(),
        about: link.about.clone(),
        url: match link.to.href(&a.repo) {
            path if path.starts_with('/') => server.join(&path),
            address => address,
        },
    });
    Ok(Json(TemplatesBody {
        untrusted_content: true,
        origin: super::TextOrigin::Writer,
        issues: found.issues.iter().map(issue_body).collect(),
        blank_issues: found.offers_blank(),
        links: links.collect(),
        merge_request: found.merge_request.clone(),
        problems: problems.into_iter().map(problem_body).collect(),
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/templates",
        Access::Resource,
        axum::routing::get(get_templates),
    )
}
