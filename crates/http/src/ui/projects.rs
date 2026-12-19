// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Projects tab of a repository: its projects as the default branch
//! defines them, with what's wrong in `.slath/projects.toml`.

use askama::Template;
use axum::Form;
use axum::Router;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use slath_core::authz::Action;
use slath_core::projects::Issue;

use super::browse::{Readme, render_readme};
use super::repos::RepoHeader;
use super::{PageCtx, Time, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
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

/// A project of the Projects tab with what's open in it.
struct ListRow {
    row: ProjectRow,
    /// Its open merge requests by readiness; no segments without any.
    bar: ReadinessBar,
    open_issues: i64,
}

#[derive(Template)]
#[template(path = "repo/projects.html")]
struct ProjectsPage {
    ctx: PageCtx,
    header: RepoHeader,
    default_branch: String,
    /// The file on the default branch, if it's there.
    file_href: Option<String>,
    rows: Vec<ListRow>,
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
    let names: Vec<String> = v.projects.iter().map(|p| p.project.name.clone()).collect();
    let counts = state.services.project_counts(&a, &names).await?;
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
        rows: v
            .projects
            .into_iter()
            .zip(counts)
            .map(|(p, c)| ListRow {
                row: ProjectRow::new(p),
                bar: ReadinessBar::new(c.merge_requests),
                open_issues: c.issues,
            })
            .collect(),
        errors: v.errors,
        notices: v.notices,
    }))
}

/// One segment of a readiness bar and its legend entry.
pub(crate) struct BarSegment {
    /// `done`, `blocking`, `waiting`, or `unknown`.
    pub tone: &'static str,
    /// Where it starts and how wide it is, in percent of the bar.
    pub x: String,
    pub width: String,
    /// "2 ready".
    pub words: String,
}

/// Open merge requests by readiness, as a bar (`m::readiness_bar`).
pub(crate) struct ReadinessBar {
    pub segments: Vec<BarSegment>,
}

impl ReadinessBar {
    /// The bar of `c`; no segments when nothing is open.
    pub(crate) fn new(c: slath_service::projects::ReadinessCounts) -> Self {
        Self::of(&[
            ("done", c.ready, "ready"),
            ("blocking", c.blocking, "blocking"),
            ("waiting", c.waiting, "waiting"),
            ("unknown", c.unknown, "not checked yet"),
        ])
    }

    /// A bar of counts, each a tone, a number, and what it counts
    /// ("passed"), in the order given; counts of 0 have no segment, and
    /// no count gives no segments.
    pub(crate) fn of(counts: &[(&'static str, i64, &str)]) -> Self {
        let total: i64 = counts.iter().map(|c| c.1.max(0)).sum();
        let mut segments = Vec::new();
        let mut x = 0.0;
        for &(tone, n, what) in counts {
            if n <= 0 || total <= 0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)] // counts of a page's items
            let width = n as f64 * 100.0 / total as f64;
            segments.push(BarSegment {
                tone,
                x: format!("{x:.3}"),
                width: format!("{width:.3}"),
                words: format!("{n} {what}"),
            });
            x += width;
        }
        Self { segments }
    }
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
    /// The first open merge requests touching it, all of them as a bar.
    mrs: Vec<super::merge_requests::MrRow>,
    bar: ReadinessBar,
    open_mrs: i64,
    /// The first open issues naming it; `None` while issues are off.
    issues: Option<Vec<super::issues::IssueRow>>,
    open_issues: i64,
    can_create_issue: bool,
    /// Whether the viewer watches it; `None` signed out.
    watching: Option<bool>,
    /// Rows aren't grouped by readiness here (`repo/merge_request_row.html`).
    grouped: bool,
}

impl ProjectPage {
    fn label_href(&self, name: &str) -> String {
        super::labels::filter_href(&self.header.namespace, &self.header.name, "labels", name)
    }

    fn mr_label_href(&self, name: &str) -> String {
        super::merge_requests::mr_label_href(&self.header, name)
    }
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
        Some((name, data)) if data.len() <= limit => {
            // Relative links point into the project's root on the default
            // branch.
            let prefix = |kind: &str| {
                format!(
                    "/{}/{}/{kind}/{}",
                    a.repo.namespace,
                    a.repo.name,
                    super::browse::pct(a.repo.default_branch.as_bytes())
                )
            };
            let base = slath_markup::RelativeBase {
                tree: prefix("tree"),
                raw: prefix("raw"),
                dir: p.view.project.root.clone(),
            };
            render_readme(&state, name, &data, Some(base)).await
        }
        _ => None,
    };
    let work = p.work;
    let ids: Vec<uuid::Uuid> = work.issues.iter().flatten().map(|i| i.id).collect();
    let mut meta = state.services.issue_meta(&ids).await?;
    let issues = work
        .issues
        .map(|items| super::issues::issue_rows(items, &mut meta));
    let mrs = super::merge_requests::mr_rows(&state, &a, work.merge_requests).await?;
    Ok(render(&ProjectPage {
        open_mrs: work.readiness.total(),
        bar: ReadinessBar::new(work.readiness),
        mrs,
        issues,
        open_issues: work.open_issues,
        can_create_issue: a.can(&subject, Action::IssueCreate),
        watching: p.watching,
        grouped: false,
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

#[derive(serde::Deserialize)]
struct WatchForm {
    /// `watching`, or `default` to stop.
    state: String,
}

async fn project_subscription(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, name)): Path<(String, String, String)>,
    Form(f): Form<WatchForm>,
) -> Result<Response, AppError> {
    state
        .services
        .set_project_watch(&s.subject, &ns, &repo, &name, &f.state)
        .await?;
    // The name may be any text when stopping, so it's encoded.
    let to = format!("/{ns}/{repo}/projects/{}", super::issues::enc(&name));
    Ok(Redirect::to(&to).into_response())
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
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
        .route_as(
            "/{ns}/{repo}/projects/{name}/subscription",
            Access::Resource,
            post(project_subscription),
        )
}

#[cfg(test)]
mod tests {
    use super::ReadinessBar;
    use slath_service::projects::ReadinessCounts;

    #[test]
    fn a_readiness_bar_splits_by_share_and_leaves_out_empty_states() {
        let bar = ReadinessBar::new(ReadinessCounts {
            ready: 1,
            blocking: 0,
            waiting: 2,
            unknown: 1,
        });
        let got: Vec<_> = bar
            .segments
            .iter()
            .map(|s| (s.tone, s.x.as_str(), s.width.as_str(), s.words.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("done", "0.000", "25.000", "1 ready"),
                ("waiting", "25.000", "50.000", "2 waiting"),
                ("unknown", "75.000", "25.000", "1 not checked yet"),
            ]
        );
        assert!(
            ReadinessBar::new(ReadinessCounts::default())
                .segments
                .is_empty()
        );
    }
}
