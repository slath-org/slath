// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/merge-requests/{n}/ci-changes`: what a merge request
//! changes in the workflows of Slath's own CI.

use std::collections::BTreeSet;

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use serde::Serialize;
use slath_service::ci_changes::{
    Access as TokenAccess, Change, JobDifference, Permissions, Side, Trigger, WorkflowDifference,
};
use utoipa::ToSchema;

use super::request::Query;
use super::support::{PageParams, page_of};
use super::{ApiSubject, TextOrigin};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A workflow file that isn't the same after the merge request.
#[derive(Serialize, ToSchema)]
pub struct CiWorkflowChange {
    /// Always `true`: all of it comes from the files of the merge request.
    pub untrusted_content: bool,
    /// Always `code`.
    pub origin: TextOrigin,
    pub path: String,
    /// What the workflow calls itself.
    pub name: Option<String>,
    /// `new`, `gone`, or `changed`.
    pub change: String,
    /// What's wrong with the new version, or that there's too much in the
    /// file to compare it. The lists are empty then.
    pub error: Option<String>,
    /// The events that start it, by name.
    pub triggers: Vec<CiTriggerChange>,
    /// The keys that changed outside of `on` and `jobs`, such as `env`.
    pub settings: Vec<String>,
    /// The jobs of both versions, those that are gone last.
    pub jobs: Vec<CiJobChange>,
}

#[derive(Serialize, ToSchema)]
pub struct CiTriggerChange {
    /// Such as `push`.
    pub event: String,
    /// `new`, `gone`, `changed`, or `same`.
    pub change: String,
    /// Its settings in each version, such as `{branches: "main"}`. Empty if
    /// it has none or isn't there.
    pub before: String,
    pub after: String,
}

#[derive(Serialize, ToSchema)]
pub struct CiJobChange {
    pub id: String,
    /// `new`, `gone`, `changed`, or `same`. What a workflow sets for all of
    /// its jobs counts for each.
    pub change: String,
    /// The keys that changed. Empty for a new job and one that's gone.
    pub keys: Vec<String>,
    /// `null` for a new job.
    pub before: Option<CiJobSide>,
    /// `null` for a job that's gone.
    pub after: Option<CiJobSide>,
}

/// What a job is in one version.
#[derive(Serialize, ToSchema)]
pub struct CiJobSide {
    /// Where it begins in this version of the file, from 1.
    pub line: usize,
    /// The jobs that come before it.
    pub needs: Vec<String>,
    /// Its `if`, as the file has it.
    pub condition: Option<String>,
    /// The jobs it becomes. Empty if only a run can tell.
    pub names: Vec<String>,
    /// What a runner must have, as the file has it.
    pub labels: Vec<String>,
    /// What the job's token may do.
    pub permissions: CiJobPermissions,
    /// The names of the secrets it reads, whether they exist or not; `null`
    /// if it computes a name, which can be any.
    pub secrets: Option<BTreeSet<String>>,
    /// The same for variables.
    pub variables: Option<BTreeSet<String>>,
}

/// Each is `none`, `read`, or `write`. With `id_token`, the job can sign in to
/// other services as this repository.
#[derive(Serialize, ToSchema)]
pub struct CiJobPermissions {
    pub contents: &'static str,
    pub statuses: &'static str,
    pub issues: &'static str,
    pub merge_requests: &'static str,
    pub id_token: &'static str,
}

#[derive(Serialize, ToSchema)]
pub struct CiWorkflowChangePage {
    pub items: Vec<CiWorkflowChange>,
    pub next_cursor: Option<String>,
}

fn named(change: Change) -> String {
    let name = match change {
        Change::New => "new",
        Change::Gone => "gone",
        Change::Changed => "changed",
        Change::Same => "same",
    };
    name.to_owned()
}

impl From<&WorkflowDifference> for CiWorkflowChange {
    fn from(of: &WorkflowDifference) -> Self {
        Self {
            untrusted_content: true,
            origin: TextOrigin::Code,
            path: of.path.clone(),
            name: of.name.clone(),
            change: named(of.change),
            error: of.problem.clone(),
            triggers: of.triggers.iter().map(Into::into).collect(),
            settings: of.settings.clone(),
            jobs: of.jobs.iter().map(Into::into).collect(),
        }
    }
}

impl CiWorkflowChange {
    /// Without the jobs and triggers that stay as they are.
    pub fn only_changes(of: &WorkflowDifference) -> Self {
        let mut of = Self::from(of);
        of.triggers.retain(|trigger| trigger.change != "same");
        of.jobs.retain(|job| job.change != "same");
        of
    }
}

impl From<&Trigger> for CiTriggerChange {
    fn from(of: &Trigger) -> Self {
        Self {
            event: of.event.clone(),
            change: named(of.change),
            before: of.before.clone(),
            after: of.after.clone(),
        }
    }
}

impl From<&JobDifference> for CiJobChange {
    fn from(of: &JobDifference) -> Self {
        Self {
            id: of.id.clone(),
            change: named(of.change),
            keys: of.keys.clone(),
            before: of.before.as_ref().map(Into::into),
            after: of.after.as_ref().map(Into::into),
        }
    }
}

impl From<&Side> for CiJobSide {
    fn from(of: &Side) -> Self {
        Self {
            line: of.line,
            needs: of.needs.clone(),
            condition: of.condition.clone(),
            names: of.names.clone(),
            labels: of.labels.clone(),
            permissions: of.permissions.into(),
            secrets: of.secrets.clone(),
            variables: of.variables.clone(),
        }
    }
}

impl From<Permissions> for CiJobPermissions {
    fn from(of: Permissions) -> Self {
        let name = |access| match access {
            TokenAccess::None => "none",
            TokenAccess::Read => "read",
            TokenAccess::Write => "write",
        };
        Self {
            contents: name(of.contents),
            statuses: name(of.statuses),
            issues: name(of.issues),
            merge_requests: name(of.merge_requests),
            id_token: if of.id_token { "write" } else { "none" },
        }
    }
}

/// What a merge request changes in the workflows of Slath's own CI: jobs and
/// triggers that are new or gone, and for each job its runner, permissions,
/// secrets, and variables before and after. It compares what the files say,
/// whatever event comes.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/ci-changes", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), PageParams),
    responses((status = 200, body = CiWorkflowChangePage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_ci_changes(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let place = (ns.as_str(), repo.as_str(), number);
    let changes = state.services.mr_ci_changes(&s, place).await?;
    let more = changes.workflows.len() > offset.saturating_add(limit);
    let shown = changes.workflows.iter().skip(offset).take(limit);
    let shown: Vec<CiWorkflowChange> = shown.map(Into::into).collect();
    Ok(page_of(&state, &uri, shown, offset, limit, more))
}

pub fn router() -> Router<AppState> {
    Router::new().route_as(
        "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/ci-changes",
        Access::Resource,
        axum::routing::get(list_ci_changes),
    )
}
