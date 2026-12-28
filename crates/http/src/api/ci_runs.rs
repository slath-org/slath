// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/repos/{ns}/{repo}/runs`: CI runs.

use std::collections::BTreeMap;

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use slath_db::ci_attempts::AttemptInfo;
use slath_db::ci_runs::{JobInfo, RunInfo, TaskInfo};
use slath_service::ci_again::Again;
use slath_service::ci_dispatch::DispatchRequest;
use slath_service::ci_open_runs::{JobCounts, OpenRun};
use slath_service::ci_run_access::{RunAt, RunDetails, RunQuery, StepInfo, steps_of, task_id};
use slath_service::ci_times::{Left, Times};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use super::ci_artifacts::CiArtifact;
use super::request::{Json, Query};
use super::support::{PageParams, page_of};
use super::{ApiSubject, ApiUser, TextOrigin};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use crate::ui::Time;

/// One workflow file at one commit, started by an event.
#[derive(Serialize, ToSchema)]
pub struct CiRun {
    /// Counts up in the repository.
    pub number: i32,
    /// Always `true`: names and errors come from the workflow file.
    pub untrusted_content: bool,
    /// Always `code`.
    pub origin: TextOrigin,
    pub workflow_path: String,
    /// As the names of its statuses have it.
    pub workflow_name: String,
    pub commit_oid: String,
    /// Full name of the branch or tag.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// `push`, `pull_request`, `merge_group`, `workflow_dispatch`, or
    /// `schedule`.
    pub event: String,
    /// Whether it runs jobs with `fails-without-change` on the code before
    /// the change of a merge request, with only its tests. What it shows is
    /// a check on the commit of the run with the change.
    pub without_change: bool,
    /// The number of the run with the change, for one without it.
    pub with_change_run: Option<i32>,
    /// The number of the newest run without the change, for one with it.
    pub without_change_run: Option<i32>,
    /// Who started it; `null` if nobody did, and once that account is gone.
    pub actor: Option<String>,
    /// `trusted` or `external`. An external run gets no secrets and needs
    /// approval, unless it's isolated.
    pub trust: String,
    /// Whether it has code of bots and runs without approval, but only on
    /// ephemeral runners.
    pub is_isolated: bool,
    /// The secrets that its jobs read, if they're the reason why code of
    /// bots needs approval. It doesn't get them with it either. `*` is one
    /// whose name is computed.
    pub withheld_secrets: Vec<String>,
    /// When an external run was approved.
    pub approved_at: Option<String>,
    /// Who approved it; `null` if a setting did, and once that account is
    /// gone.
    pub approved_by: Option<String>,
    /// `awaiting_approval`, `waiting` (for its concurrency group),
    /// `running`, `success`, `failure`, `cancelled`, or `error` (it
    /// couldn't run).
    pub state: String,
    /// Counts up from 1 each time it runs again.
    pub attempt: i32,
    /// Why it couldn't run.
    pub error: Option<String>,
    pub concurrency_group: Option<String>,
    /// When it was asked to stop. It ends once its jobs have.
    pub cancel_requested_at: Option<String>,
    /// Who asked; `null` if a newer run of its group did.
    pub cancel_requested_by: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// One attempt of a run. The first one is what the event started.
#[derive(Serialize, ToSchema)]
pub struct CiAttempt {
    pub attempt: i32,
    /// Who ran it again. Missing for the first one, and if the account was
    /// deleted.
    pub started_by: Option<String>,
    /// `failed` or `all`: the jobs that ran again. Missing for the first one.
    pub jobs: Option<String>,
    /// `trusted` or `external`.
    pub trust: String,
    /// As that of a run.
    pub state: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl From<AttemptInfo> for CiAttempt {
    fn from(info: AttemptInfo) -> Self {
        Self {
            attempt: info.attempt,
            started_by: info.started_by,
            jobs: info.jobs,
            trust: info.trust,
            state: info.state,
            created_at: iso(info.created_at),
            started_at: info.started_at.map(iso),
            finished_at: info.finished_at.map(iso),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct CiRunPage {
    pub items: Vec<CiRun>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct CiRunDetails {
    #[serde(flatten)]
    pub run: CiRun,
    /// All of them, the first one first. The run's state, times, jobs, and
    /// artifacts are those of the newest one, or of the one asked for.
    pub attempts: Vec<CiAttempt>,
    /// What a run that was started by hand has been given, as text; `null`
    /// for others.
    pub inputs: Option<BTreeMap<String, String>>,
    /// The jobs of the workflow file, in its order.
    pub jobs: Vec<CiJob>,
    /// What its jobs have kept, by name.
    pub artifacts: Vec<CiArtifact>,
    /// How long the run may still take; `null` if it doesn't run, or if
    /// that isn't known for one of its jobs.
    pub estimate: Option<CiEstimate>,
}

/// How long something may still take, so that you know when to ask again.
/// It's a guess from the last successful runs of the same jobs, at least 3.
#[derive(Serialize, ToSchema)]
pub struct CiEstimate {
    /// The same as `most_seconds_left` if those took about the same time.
    pub least_seconds_left: i64,
    pub most_seconds_left: i64,
    /// It has taken longer than usual already. Both numbers are 0 then.
    pub is_overdue: bool,
}

/// A run that hasn't ended.
#[derive(Serialize, ToSchema)]
pub struct CiOpenRun {
    pub number: i32,
    /// The name of its workflow.
    pub name: String,
    pub event: String,
    /// `awaiting_approval`, `waiting`, or `running`.
    pub state: String,
    pub jobs: CiJobCounts,
    /// `null` if it doesn't run yet, or if it isn't known for one of its
    /// jobs.
    pub estimate: Option<CiEstimate>,
}

/// How many of a run's jobs are how far. Each combination of a matrix is
/// one, and skipped jobs aren't counted.
#[derive(Serialize, ToSchema)]
pub struct CiJobCounts {
    pub passed: i64,
    pub failed: i64,
    pub running: i64,
    pub waiting: i64,
}

impl From<OpenRun> for CiOpenRun {
    fn from(open: OpenRun) -> Self {
        let JobCounts {
            passed,
            failed,
            running,
            waiting,
        } = open.jobs;
        Self {
            number: open.run.number,
            name: open.run.workflow_name,
            event: open.run.event,
            state: open.run.state,
            jobs: CiJobCounts {
                passed,
                failed,
                running,
                waiting,
            },
            estimate: open.left.map(Into::into),
        }
    }
}

/// A job of the workflow file.
#[derive(Serialize, ToSchema)]
pub struct CiJob {
    /// Its ID in the file.
    pub id: String,
    pub needs: Vec<String>,
    /// `blocked` (jobs it needs haven't finished), `waiting` (for its
    /// concurrency group), `queued`, `running`, `success`, `failure`,
    /// `cancelled`, or `skipped`. With a matrix, of all its tasks together.
    pub state: String,
    /// Why its settings couldn't be computed.
    pub error: Option<String>,
    /// What runners get: one, or one for each combination of its matrix.
    /// Empty until the jobs it needs have finished.
    pub tasks: Vec<CiTask>,
}

#[derive(Serialize, ToSchema)]
pub struct CiTask {
    /// The job's ID in the file; with a matrix also the number of the
    /// combination, such as `test.2`. Its log is
    /// `…/runs/{number}/jobs/{id}/log.txt`.
    pub id: String,
    pub name: String,
    /// The context of its commit status, as branch rules require it.
    pub status_context: String,
    /// The runner must have all of them.
    pub labels: Vec<String>,
    /// `waiting` (for its concurrency group), `queued`, `running`, `success`,
    /// `failure`, `cancelled`, or `error`.
    pub state: String,
    /// Why it ended as it did, if no step says it.
    pub message: Option<String>,
    /// `trusted_run` if it's `queued`, but the runners that could take it
    /// don't take code from outside. See `…/merge-requests/{n}/run-trusted`.
    pub waits_for: Option<String>,
    pub steps: Vec<CiStep>,
    /// The size of its log so far, in bytes.
    pub log_bytes: i64,
    /// The attempt that ran it: an earlier one if it had passed then.
    pub attempt: i32,
    pub queued_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// How long it may still take; `null` if it doesn't run, or if that
    /// isn't known.
    pub estimate: Option<CiEstimate>,
}

#[derive(Serialize, ToSchema)]
pub struct CiStep {
    /// From 1. The log can be read for one step.
    pub number: usize,
    /// Its name in the workflow file, or what it runs.
    pub name: String,
    /// `waiting`, `running`, `success`, `failure`, `ignored_failure` (it
    /// has `continue-on-error`), `cancelled`, or `skipped`.
    pub state: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// Of its program, if that's why the step failed.
    pub exit_code: Option<i32>,
}

fn iso(at: OffsetDateTime) -> String {
    Time::from(at).iso
}

impl From<RunInfo> for CiRun {
    fn from(run: RunInfo) -> Self {
        Self {
            number: run.number,
            untrusted_content: true,
            origin: TextOrigin::Code,
            workflow_path: run.workflow_path,
            workflow_name: run.workflow_name,
            commit_oid: run.commit_oid,
            ref_name: String::from_utf8_lossy(&run.ref_name).into_owned(),
            event: run.event,
            without_change: run.is_without_change,
            with_change_run: run.with_change,
            without_change_run: run.without_change,
            actor: run.actor,
            trust: run.trust,
            is_isolated: run.is_isolated,
            withheld_secrets: run.withheld_secrets,
            approved_at: run.approved_at.map(iso),
            approved_by: run.approved_by,
            state: run.state,
            attempt: run.attempt,
            error: run.error,
            concurrency_group: run.concurrency_group,
            cancel_requested_at: run.cancel_requested_at.map(iso),
            cancel_requested_by: run.cancel_requested_by,
            created_at: iso(run.created_at),
            started_at: run.started_at.map(iso),
            finished_at: run.finished_at.map(iso),
        }
    }
}

impl From<Left> for CiEstimate {
    fn from(left: Left) -> Self {
        let (least, most) = match left {
            Left::About(seconds) => (seconds, seconds),
            Left::Between(least, most) => (least, most),
            Left::Overdue => (0, 0),
        };
        Self {
            least_seconds_left: least,
            most_seconds_left: most,
            is_overdue: left == Left::Overdue,
        }
    }
}

impl CiJob {
    fn new((job, tasks): (JobInfo, Vec<TaskInfo>), times: &Times, now: OffsetDateTime) -> Self {
        let any = |state: &str| tasks.iter().any(|task| task.state == state);
        let all_wait = tasks
            .iter()
            .all(|t| t.state == "queued" || t.state == "waiting");
        let state = match job.outcome {
            Some(outcome) => outcome,
            None if tasks.is_empty() => "blocked".to_owned(),
            // Some have ended, or a runner has one.
            None if !all_wait => "running".to_owned(),
            None if any("queued") => "queued".to_owned(),
            None => "waiting".to_owned(),
        };
        let step = |(index, step): (usize, StepInfo)| CiStep {
            number: index + 1,
            name: step.name,
            state: step.state.to_owned(),
            started_at: step.started_at.map(iso),
            finished_at: step.finished_at.map(iso),
            exit_code: step.exit_code,
        };
        let task = |task: TaskInfo| CiTask {
            id: task_id(&task),
            estimate: times.of_job(&task, now).map(|job| job.left.into()),
            steps: steps_of(&task).into_iter().enumerate().map(step).collect(),
            message: task.message,
            waits_for: task.needs_trust.then(|| "trusted_run".to_owned()),
            log_bytes: task.log_size,
            attempt: task.run_attempt,
            name: task.name,
            status_context: task.context,
            labels: task.labels,
            state: task.state,
            queued_at: iso(task.queued_at),
            started_at: task.started_at.map(iso),
            finished_at: task.finished_at.map(iso),
        };
        Self {
            id: job.key,
            needs: job.needs,
            state,
            error: job.error,
            tasks: tasks.into_iter().map(task).collect(),
        }
    }
}

impl From<RunDetails> for CiRunDetails {
    fn from(details: RunDetails) -> Self {
        let now = OffsetDateTime::now_utc();
        let estimate = details.times.of_run(&details, now).map(Into::into);
        let times = details.times;
        let jobs = details.jobs.into_iter();
        Self {
            estimate,
            run: details.run.into(),
            attempts: details.attempts.into_iter().map(Into::into).collect(),
            inputs: details.inputs,
            jobs: jobs.map(|job| CiJob::new(job, &times, now)).collect(),
            artifacts: details.artifacts.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CiRunQuery {
    /// Full ID of a commit.
    pub commit: Option<String>,
    /// A branch, or the full name of a branch or tag (`refs/tags/v1`).
    #[serde(rename = "ref")]
    #[param(rename = "ref")]
    pub ref_name: Option<String>,
    pub state: Option<String>,
}

/// A repository's CI runs, newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/runs", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), CiRunQuery, PageParams),
    responses((status = 200, body = CiRunPage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_runs(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<CiRunQuery>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let query = RunQuery {
        commit: q.commit,
        ref_name: q.ref_name,
        state: q.state,
        is_over: None,
    };
    let (runs, more) = state
        .services
        .ci_runs(&s, (&ns, &repo), &query, (offset, limit))
        .await?;
    let runs: Vec<CiRun> = runs.into_iter().map(Into::into).collect();
    Ok(page_of(&state, &uri, runs, offset, limit, more))
}

/// A CI run with its jobs.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/runs/{number}", tag = "ci", security((), ("token" = ["repo:read"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), AttemptQuery),
    responses((status = 200, body = CiRunDetails), (status = 404, body = super::Problem)))]
pub async fn get_run(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<AttemptQuery>,
) -> Result<Json<CiRunDetails>, AppError> {
    let run = state
        .services
        .ci_run(&s, (&ns, &repo), q.of(number))
        .await?;
    Ok(Json(run.into()))
}

/// Which attempt of a run something is about.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AttemptQuery {
    /// An earlier attempt of the run; without it, the newest one.
    #[param(minimum = 1)]
    pub attempt: Option<i32>,
}

impl AttemptQuery {
    pub(crate) fn of(&self, number: i32) -> RunAt {
        RunAt {
            number,
            attempt: self.attempt,
        }
    }
}

/// Which jobs run again.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum JobsAgain {
    Failed,
    All,
}

impl From<JobsAgain> for Again {
    fn from(jobs: JobsAgain) -> Self {
        match jobs {
            JobsAgain::Failed => Self::Failed,
            JobsAgain::All => Self::All,
        }
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RerunBody {
    /// `failed`: the jobs that didn't pass, and all that need one of them. Of
    /// a matrix, only the combinations that didn't pass. The others keep
    /// their results, outputs, and artifacts. `all`: every job.
    pub jobs: JobsAgain,
}

/// Runs a CI run that has ended again, as a new attempt: for the same commit,
/// with the same workflow file and inputs, and with the variables and
/// secrets as they are now. Earlier attempts stay. `409` says why it can't,
/// for example if it hasn't ended, or if nothing failed.
/// If someone on whose word it was trusted can't write anymore, it waits for
/// an approval.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/rerun", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = RerunBody,
    responses((status = 200, body = CiRunDetails), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn rerun_run(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CiRunDetails>, AppError> {
    let action = slath_core::authz::Action::CiRerun;
    let body: RerunBody = super::support::body_for(&state, &s, (&ns, &repo), action, body).await?;
    let jobs = body.jobs.into();
    let services = &state.services;
    let run = services
        .rerun_ci_run(&s, (&ns, &repo), (number, jobs))
        .await?;
    Ok(Json(run.into()))
}

/// What to start.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchBody {
    /// The workflow's file in `.slath/workflows`, such as `release.yml`.
    pub workflow: String,
    /// A branch, or the full name of a branch or tag (`refs/tags/v1`).
    /// Default: the default branch.
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    /// Values for the inputs that the workflow declares. They're shown to
    /// everyone who can read the run, so they must not contain secrets.
    #[serde(default)]
    #[schema(value_type = std::collections::BTreeMap<String, serde_json::Value>)]
    pub inputs: std::collections::BTreeMap<String, InputValue>,
}

/// Text, a number, or a yes or no.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum InputValue {
    Text(String),
    Boolean(bool),
    Number(serde_json::Number),
}

impl std::fmt::Display for InputValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            Self::Boolean(yes) => yes.fmt(f),
            Self::Number(number) => number.fmt(f),
        }
    }
}

/// Starts a workflow by hand, at the commit that the branch or tag has now.
/// The workflow has to declare `workflow_dispatch`. For people only.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/runs", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path)), request_body = DispatchBody,
    responses((status = 201, body = CiRunDetails), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn dispatch_run(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<CiRunDetails>), AppError> {
    let action = slath_core::authz::Action::CiDispatch;
    let body: DispatchBody =
        super::support::body_for(&state, &s, (&ns, &repo), action, body).await?;
    let inputs = body.inputs.iter();
    let request = DispatchRequest {
        workflow: body.workflow,
        ref_name: body.ref_name,
        inputs: inputs
            .map(|(name, value)| (name.clone(), value.to_string()))
            .collect(),
    };
    let services = &state.services;
    let run = services
        .dispatch_workflow(&s, (&ns, &repo), &request)
        .await?;
    Ok((StatusCode::CREATED, Json(run.into())))
}

/// Stops a CI run. Jobs that no runner has yet are cancelled at once; the
/// run ends when the others have stopped. A run that has already ended
/// stays as it is.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/cancel", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = CiRunDetails), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn cancel_run(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<CiRunDetails>, AppError> {
    let services = &state.services;
    let run = services.cancel_ci_run(&s, (&ns, &repo), number).await?;
    Ok(Json(run.into()))
}

/// Lets an external run start, and with it all others of its commit that
/// wait for approval, also those that come later. Another commit needs an
/// approval of its own. For people only.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/runs/{number}/approve", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = CiRunDetails), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn approve_run(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<CiRunDetails>, AppError> {
    let services = &state.services;
    let run = services.approve_ci_run(&s, (&ns, &repo), number).await?;
    Ok(Json(run.into()))
}

/// The commit that a person vouches for.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunTrusted {
    /// The head you have looked at. If someone has pushed since, nothing
    /// happens (`409`, `head_moved`).
    pub expected_head_oid: String,
}

#[derive(Serialize, ToSchema)]
pub struct TrustedRuns {
    /// The numbers of the runs that go on as trusted.
    pub runs: Vec<i32>,
}

/// Lets CI run the head of a merge request as if you had pushed it: with
/// secrets, and on runners that take no code from outside. What has passed
/// isn't repeated. The newest revision must have a review by someone with
/// write access who isn't its author (`409`, `not_reviewed`). Another commit
/// needs a decision of its own. For people only.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/run-trusted", tag = "ci", security(("token" = ["repo:write"])), params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = RunTrusted,
    responses((status = 200, body = TrustedRuns), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn run_trusted(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<TrustedRuns>, AppError> {
    let action = slath_core::authz::Action::CiRunTrusted;
    let body: RunTrusted = super::support::body_for(&state, &s, (&ns, &repo), action, body).await?;
    let of = (ns.as_str(), repo.as_str(), number);
    let runs = state
        .services
        .run_trusted(&s, of, &body.expected_head_oid)
        .await?;
    Ok(Json(TrustedRuns { runs }))
}

pub fn router() -> Router<AppState> {
    use axum::routing::{get, post};
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/run-trusted",
            Access::Resource,
            post(run_trusted),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/runs",
            Access::Resource,
            get(list_runs).post(dispatch_run),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/runs/{number}",
            Access::Resource,
            get(get_run),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/runs/{number}/cancel",
            Access::Resource,
            post(cancel_run),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/runs/{number}/rerun",
            Access::Resource,
            post(rerun_run),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/runs/{number}/approve",
            Access::Resource,
            post(approve_run),
        )
}
