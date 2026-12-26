// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The runs that go on, for the page of a repository's runs and for that of
//! an organization. Both ask again every few seconds.

use std::collections::HashMap;

use askama::Template;
use axum::Router;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use slath_service::ci_open_runs::{JobCounts, OpenRun};

use super::ci_left;
use super::ci_runs::RunRow;
use super::profiles::org_of;
use super::projects::ReadinessBar;
use super::{HxRequest, PageCtx, render, render_hx};
use crate::AppState;
use crate::auth::MaybeSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// Shown at most. More change faster than anyone reads.
pub(super) const MOST: usize = 50;

#[derive(Default)]
pub(super) struct Running {
    pub rows: Vec<OpenRow>,
    pub has_more: bool,
}

pub(super) struct OpenRow {
    pub href: String,
    pub row: RunRow,
    /// How far its jobs are.
    pub jobs: ReadinessBar,
    /// The same in words.
    pub words: String,
    /// How long it may still run, if that's known.
    pub left: String,
}

impl Running {
    pub fn new(
        namespace: &str,
        (runs, has_more): (Vec<OpenRun>, bool),
        subjects: &HashMap<String, String>,
    ) -> Self {
        let rows = runs.into_iter().map(|open| {
            let jobs = jobs_bar(open.jobs);
            let words = jobs.segments.iter().map(|part| part.words.as_str());
            OpenRow {
                href: format!("/{namespace}/{}/runs/{}", open.repo, open.run.number),
                words: words.collect::<Vec<_>>().join(", "),
                left: open.left.map(ci_left::of_run).unwrap_or_default(),
                row: RunRow::new(open.run, subjects),
                jobs,
            }
        });
        Self {
            rows: rows.collect(),
            has_more,
        }
    }
}

fn jobs_bar(jobs: JobCounts) -> ReadinessBar {
    ReadinessBar::of(&[
        ("done", jobs.passed, "passed"),
        ("blocking", jobs.failed, "failed"),
        ("waiting", jobs.running, "running"),
        ("unknown", jobs.waiting, "waiting"),
    ])
}

#[derive(Template)]
#[template(path = "org_runs_live.html")]
struct OrgRunsLive<'a> {
    ctx: &'a PageCtx,
    org: &'a str,
    running: &'a Running,
}

#[derive(Template)]
#[template(path = "org_runs.html")]
struct OrgRunsPage {
    ctx: PageCtx,
    org: String,
    running: Running,
    is_member: bool,
    can_manage: bool,
}

/// What runs in the repositories of an organization, as far as the viewer
/// can read them.
async fn org_runs(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    hx: HxRequest,
    Path(org): Path<String>,
) -> Result<Response, AppError> {
    if !state.config.ci.enabled {
        return Err(AppError::not_found());
    }
    let (subject, services) = (session.subject(), &state.services);
    let (org, id) = org_of(&state, &org).await?;
    let runs = services.open_ci_runs_of_org(&subject, id, MOST).await?;
    let infos: Vec<_> = runs.0.iter().map(|open| &open.run).collect();
    let subjects = services.run_subjects(&infos).await;
    let repos: Vec<_> = runs.0.iter().map(|open| open.repo.clone()).collect();
    let mut running = Running::new(&org, runs, &subjects);
    for (open, repo) in running.rows.iter_mut().zip(repos) {
        open.row.of_repo(repo);
    }
    if hx.partial {
        let live = OrgRunsLive {
            ctx: &ctx,
            org: &org,
            running: &running,
        };
        return Ok(render_hx(hx, &live, &live));
    }
    let view = services.org_view(&subject, id).await?;
    Ok(render(&OrgRunsPage {
        is_member: view.viewer_role.is_some(),
        can_manage: view.can_manage,
        org,
        running,
        ctx,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as("/{org}/-/runs", Access::Resource, get(org_runs))
}
