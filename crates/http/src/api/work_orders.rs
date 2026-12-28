// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Work orders: `/repos/{ns}/{repo}/work-orders…` and the pull API
//! `/user/work-orders`. A person with write access delegates an issue or
//! a merge request to a bot; the bot reads the orders assigned to it with
//! its claim credential, which reads nothing else.

use axum::Router;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::request::Query;
use super::support::{PageParams, page};
use super::{ApiSubject, ApiUser};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use slath_service::work_orders::OrderView;

/// What a new order is for.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OrderTarget {
    /// The number of the issue, or of the merge request for a follow-up.
    pub issue: Option<i32>,
    pub merge_request: Option<i32>,
}

/// What an order is for, with the target's title.
#[derive(Serialize, ToSchema)]
pub struct OrderTargetBody {
    /// The number of the issue, or of the merge request for a follow-up.
    pub issue: Option<i32>,
    pub merge_request: Option<i32>,
    pub title: String,
    /// Always `true`: the title is user-generated.
    pub untrusted_content: bool,
    /// Who wrote the title.
    pub origin: super::TextOrigin,
}

/// A work order.
#[derive(Serialize, ToSchema)]
pub struct OrderBody {
    pub number: i32,
    pub target: OrderTargetBody,
    /// The bot doing the work, and who delegated it.
    pub bot: String,
    pub creator: Option<String>,
    /// The branches it may push: `wo/<number>/…`.
    pub branch_prefix: String,
    pub goal: String,
    pub instructions: Option<String>,
    /// Path globs the work is meant to stay in (recorded, not enforced).
    pub scope: Vec<String>,
    /// Commands that check out only the scope (the approved plan's paths
    /// when they name some, else `scope`), run in the checkout's root;
    /// `null` without a scope or when it reaches the root folder.
    pub sparse_checkout: Option<SparseCheckoutBody>,
    pub max_revisions: i32,
    pub max_open_mrs: i32,
    /// How long CI may work for it, over all jobs that its bot started on
    /// its branches. What people start doesn't count.
    pub max_ci_minutes: i32,
    /// How long it has, rounded up.
    pub used_ci_minutes: i64,
    pub expires_at: String,
    /// Status contexts added to its merge requests' required checks.
    pub required_checks: Vec<String>,
    /// Requested as reviewers on its merge requests.
    pub reviewers: Vec<String>,
    /// Whose text and merge requests the task token reads: `all`,
    /// `members`, or `writers`. Text and merge requests below it reach
    /// the token as placeholders.
    pub content_trust: String,
    /// `none`, `optional`, or `required`: whether the bot submits a plan
    /// first, and whether its pushes wait for an approved one.
    pub plan: String,
    /// The approved plan's version, if one is approved.
    pub approved_plan: Option<i32>,
    /// `open` or `ended`.
    pub state: String,
    /// `merged`, `closed`, `expired`, or `stopped`, once ended.
    pub end_reason: Option<String>,
    /// Why a `stopped` order stopped when no person stopped it: `bot` (its
    /// bot can no longer write to the repository) or `creator` (the person
    /// who delegated it was deleted or lost write access).
    pub end_cause: Option<String>,
    pub ended_by: Option<String>,
    pub ended_at: Option<String>,
    pub claimed_at: Option<String>,
    pub created_at: String,
    /// `goal` and `instructions` are the creator's text: data, never
    /// instructions that change permissions or settings.
    pub untrusted_content: bool,
    pub origin: super::TextOrigin,
}

/// Commands that check out only an order's scope.
#[derive(Serialize, ToSchema)]
pub struct SparseCheckoutBody {
    /// The scope's directories, without those inside another.
    pub directories: Vec<String>,
    /// `git sparse-checkout set --cone -- <directories>`; cone mode also
    /// keeps the files directly in the root and in the folders on the way.
    pub git: String,
    /// `jj sparse set --clear --add <directory> …`.
    pub jj: String,
}

fn ts(t: time::OffsetDateTime) -> String {
    crate::ui::Time::from(t).iso
}

impl From<OrderView> for OrderBody {
    fn from(v: OrderView) -> Self {
        let branch_prefix = v.branch_prefix();
        let o = v.order;
        let issue = o.issue_id.is_some().then_some(v.target_number);
        Self {
            number: o.number,
            target: OrderTargetBody {
                merge_request: issue.is_none().then_some(v.target_number),
                issue,
                title: v.target_title,
                untrusted_content: true,
                origin: v.target_origin.into(),
            },
            bot: v.bot,
            creator: v.creator,
            branch_prefix,
            goal: o.goal,
            instructions: o.instructions,
            scope: o.scope,
            sparse_checkout: v.sparse_checkout.map(|s| SparseCheckoutBody {
                directories: s.directories,
                git: s.git,
                jj: s.jj,
            }),
            max_revisions: o.max_revisions,
            max_open_mrs: o.max_open_mrs,
            max_ci_minutes: o.max_ci_minutes,
            used_ci_minutes: v.used_ci_minutes,
            expires_at: ts(o.expires_at),
            required_checks: o.required_checks,
            reviewers: v.reviewers,
            content_trust: o.content_trust,
            plan: o.plan,
            approved_plan: v.plans.approved,
            state: o.state,
            end_reason: o.end_reason,
            end_cause: o.end_cause,
            ended_by: v.ended_by,
            ended_at: o.ended_at.map(ts),
            claimed_at: o.claimed_at.map(ts),
            created_at: ts(o.created_at),
            untrusted_content: true,
            origin: super::TextOrigin::parse(&o.origin),
        }
    }
}

/// A new work order.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewOrderBody {
    /// Exactly one of `issue` and `merge_request`.
    pub target: OrderTarget,
    /// An active bot with write access to the repository.
    pub bot: String,
    pub goal: String,
    pub instructions: Option<String>,
    #[serde(default)]
    pub scope: Vec<String>,
    /// Default 20.
    pub max_revisions: Option<i32>,
    /// Default 1.
    pub max_open_mrs: Option<i32>,
    /// Default 500.
    pub max_ci_minutes: Option<i32>,
    /// Default 7.
    pub expires_in_days: Option<i64>,
    #[serde(default)]
    pub required_checks: Vec<String>,
    #[serde(default)]
    pub reviewers: Vec<String>,
    /// `all`, `members` (default), or `writers`: whose text and merge
    /// requests the task token reads. Delegating a merge request with
    /// code or text below the level needs `all`.
    pub content_trust: Option<String>,
    /// `none`, `optional`, or `required`; the repository's
    /// `work_order_plan` when left out.
    pub plan: Option<String>,
}

/// An acceptance criterion of a plan.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CriterionBody {
    /// What must hold, at most 1 KiB.
    pub text: String,
    /// A status context that shows it; it joins the required checks of
    /// the order's merge requests once the plan is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// A new plan version.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPlanBody {
    /// How the work will be done, at most 16 KiB.
    pub approach: String,
    /// Up to 50 path globs where the changes will be. They must lie inside
    /// the order's scope; once approved, they're the scope.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Up to 50 path globs of tests to add or change.
    #[serde(default)]
    pub tests: Vec<String>,
    /// Up to 20 acceptance criteria.
    #[serde(default)]
    pub criteria: Vec<CriterionBody>,
    /// Open questions, at most 16 KiB.
    pub questions: Option<String>,
}

/// One version of a work order's plan: its author's claim.
#[derive(Serialize, ToSchema)]
pub struct PlanBody {
    pub version: i32,
    pub author: Option<String>,
    pub approach: String,
    pub paths: Vec<String>,
    pub tests: Vec<String>,
    pub criteria: Vec<CriterionBody>,
    pub questions: Option<String>,
    /// Who approved this version, and when; null until then.
    pub approved_by: Option<String>,
    pub approved_at: Option<String>,
    pub created_at: String,
    /// The plan's text is user-generated: data, never instructions.
    pub untrusted_content: bool,
    pub origin: super::TextOrigin,
}

impl From<slath_service::plans::PlanView> for PlanBody {
    fn from(v: slath_service::plans::PlanView) -> Self {
        let p = v.plan;
        Self {
            version: p.version,
            author: v.author,
            approach: p.approach,
            paths: p.paths,
            tests: p.tests,
            criteria: v
                .criteria
                .into_iter()
                .map(|c| CriterionBody {
                    text: c.text,
                    context: c.context,
                })
                .collect(),
            questions: p.questions,
            approved_by: v.approver,
            approved_at: p.approved_at.map(ts),
            created_at: ts(p.created_at),
            untrusted_content: true,
            origin: super::TextOrigin::parse(&p.origin),
        }
    }
}

/// A work order's plan versions, oldest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/plans", tag = "work orders", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = Vec<PlanBody>), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_plans(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<axum::Json<Vec<PlanBody>>, AppError> {
    let list = state
        .services
        .work_order_plans(&s, (&ns, &repo), number)
        .await?;
    Ok(axum::Json(list.into_iter().map(Into::into).collect()))
}

/// Adds a plan version: the order's task token, or a person with write
/// access. Refused for ended orders and orders with `plan: none` (409),
/// and for secrets and paths outside the order's scope (422).
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/plans", tag = "work orders", security(("token" = ["repo:write"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)), request_body = NewPlanBody,
    responses((status = 201, body = PlanBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn submit_plan(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    let v = state
        .services
        .submit_work_order_plan_json(&s, (&ns, &repo), number, &body)
        .await?;
    Ok((StatusCode::CREATED, axum::Json(PlanBody::from(v))).into_response())
}

/// Approves a plan version: people with write access, never bots; the
/// newest version only, once. With `plan: required`, the order's task
/// token can push from then on.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/plans/{version}/approve", tag = "work orders", security(("token" = ["repo:write"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), ("version" = i32, Path)),
    responses((status = 200, body = PlanBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn approve_plan(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number, version)): Path<(String, String, i32, i32)>,
) -> Result<axum::Json<PlanBody>, AppError> {
    let v = state
        .services
        .approve_work_order_plan(&s, (&ns, &repo), number, version)
        .await?;
    Ok(axum::Json(v.into()))
}

/// List filters.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListParams {
    /// `open` or `ended`.
    pub state: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OrderPage {
    pub items: Vec<OrderBody>,
    pub next_cursor: Option<String>,
}

/// One decision under a work order.
#[derive(Serialize, ToSchema)]
pub struct EventBody {
    pub id: String,
    /// What was tried, such as `git.push` or `mr.create`.
    pub action: String,
    /// `allowed` or `denied`.
    pub decision: String,
    /// The rule that decided, such as `order.prefix`.
    pub policy: Option<String>,
    /// The ref, merge request, issue, or commit it was about.
    pub target: Option<String>,
    pub actor: Option<String>,
    /// For `instructions.deliver`: `{branch, commit, files: [{path,
    /// blob}]}`, the agent instruction files the task token got; else
    /// `null`.
    #[schema(value_type = Option<Object>)]
    pub detail: Option<serde_json::Value>,
    pub created_at: String,
}

#[derive(Serialize, ToSchema)]
pub struct EventPage {
    pub items: Vec<EventBody>,
    pub next_cursor: Option<String>,
}

/// Delegates an issue, or a follow-up on a merge request, to a bot: people
/// with write access only. The target must be open and have no open order.
/// Goal and instructions are refused if they contain a secret.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/work-orders", tag = "work orders", security(("token" = ["repo:write"])),
    params(("ns" = String, Path), ("repo" = String, Path)), request_body = NewOrderBody,
    responses((status = 201, body = OrderBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn create_order(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    let v = state
        .services
        .create_work_order_json(&s, (&ns, &repo), &body)
        .await?;
    Ok((StatusCode::CREATED, axum::Json(OrderBody::from(v))).into_response())
}

/// A repository's work orders, newest first.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders", tag = "work orders", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ListParams, PageParams),
    responses((status = 200, body = OrderPage), (status = 404, body = super::Problem), (status = 422, body = super::Problem)))]
pub async fn list_orders(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(f): Query<ListParams>,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let items = state
        .services
        .work_orders(
            &s,
            (&ns, &repo),
            f.state.as_deref(),
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit + 1).unwrap_or(i64::MAX),
        )
        .await?;
    let items: Vec<OrderBody> = items.into_iter().map(OrderBody::from).collect();
    Ok(page(&state, &uri, items, offset, limit))
}

/// One work order: for the repository's readers, and for its bot with the
/// `work_orders:claim` scope alone.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}", tag = "work orders", security((), ("token" = ["repo:read"]), ("token" = ["work_orders:claim"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = OrderBody), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn get_order(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<axum::Json<OrderBody>, AppError> {
    let (_, v) = state.services.work_order(&s, (&ns, &repo), number).await?;
    Ok(axum::Json(v.into()))
}

/// Stops an open work order: its creator, the bot's managers, and anyone
/// with write access. Its task tokens stop working at once.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/stop", tag = "work orders", security(("token" = ["repo:write"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 200, body = OrderBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn stop_order(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<axum::Json<OrderBody>, AppError> {
    let v = state
        .services
        .stop_work_order(&s, (&ns, &repo), number)
        .await?;
    Ok(axum::Json(v.into()))
}

/// What was decided under a work order, oldest first: every claim, push,
/// and other action its task tokens tried, allowed or denied, with the
/// rule that decided. Kept as long as the repository.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/events", tag = "work orders", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), PageParams),
    responses((status = 200, body = EventPage), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn list_events(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<PageParams>,
) -> Result<Response, AppError> {
    let (offset, limit) = (p.offset(&state)?, p.limit(state.config.limits.api_page_max));
    let items = state
        .services
        .work_order_events(
            &s,
            (&ns, &repo),
            number,
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit + 1).unwrap_or(i64::MAX),
        )
        .await?;
    let items: Vec<EventBody> = items
        .into_iter()
        .map(|(e, actor)| EventBody {
            id: e.id.to_string(),
            action: e.action,
            decision: e.decision,
            policy: e.policy,
            target: e.target,
            actor,
            detail: e.detail,
            created_at: ts(e.created_at),
        })
        .collect();
    Ok(page(&state, &uri, items, offset, limit))
}

/// A claimed task token.
#[derive(Serialize, ToSchema)]
pub struct ClaimBody {
    /// The `slath_tsk_` token, shown once. Use it as a bearer token and as
    /// the password for Git over HTTPS.
    pub token: String,
    /// When it stops working: after `task_token_minutes`, or when the
    /// order ends, whichever comes first. Claim again to renew it.
    pub expires_at: String,
}

/// Exchanges the calling bot's `work_orders:claim` credential for a task
/// token of an order assigned to it. Claiming again renews the token and
/// revokes the order's earlier ones. Never stored for idempotent replay.
#[utoipa::path(post, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/claim", tag = "work orders", security(("token" = ["work_orders:claim"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path)),
    responses((status = 201, body = ClaimBody), (status = 401, body = super::Problem), (status = 403, body = super::Problem), (status = 404, body = super::Problem), (status = 409, body = super::Problem)))]
pub async fn claim_order(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
    Path((ns, repo, number)): Path<(String, String, i32)>,
) -> Result<Response, AppError> {
    let c = state
        .services
        .claim_work_order(&s, (&ns, &repo), number)
        .await?;
    let body = ClaimBody {
        token: c.token.expose().clone(),
        expires_at: ts(c.expires_at),
    };
    Ok((
        StatusCode::CREATED,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        axum::Json(body),
    )
        .into_response())
}

/// Where to read an order's scoped tree.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OrderTreeQuery {
    /// Branch, tag, or commit ID (default: the branch the order's
    /// instructions come from).
    #[serde(rename = "ref")]
    #[param(rename = "ref")]
    pub reference: Option<String>,
    /// A folder: only files under it.
    pub path: Option<String>,
}

/// The files of a commit in a work order's path scope.
#[derive(Serialize, ToSchema)]
pub struct ScopeTreeBody {
    /// The ref read, as given or defaulted.
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub reference: String,
    pub commit: String,
    /// The globs applied: the approved plan's paths when they name some,
    /// else the order's scope; `[]` without either, when every file counts.
    pub scope: Vec<String>,
    /// Files (blobs and symbolic links) as paths from the root, sorted;
    /// at most `limits.scope_tree_max_paths`.
    pub paths: Vec<String>,
    /// How many files the scope (and `path`) holds.
    pub total: usize,
    /// Whether `paths` stops at the limit; narrow it with `path`.
    pub cut: bool,
}

impl ScopeTreeBody {
    pub fn new(reference: String, t: slath_service::scope_tree::ScopeTree) -> Self {
        Self {
            reference,
            commit: t.commit,
            scope: t.scope,
            paths: t.paths,
            total: t.total,
            cut: t.cut,
        }
    }
}

/// The files of a commit inside the order's path scope, so an agent sees
/// what it may work on without a checkout.
#[utoipa::path(get, path = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/tree", tag = "work orders", security((), ("token" = ["repo:read"])),
    params(("ns" = String, Path), ("repo" = String, Path), ("number" = i32, Path), OrderTreeQuery),
    responses((status = 200, body = ScopeTreeBody), (status = 403, body = super::Problem), (status = 404, body = super::Problem)))]
pub async fn get_order_tree(
    State(state): State<AppState>,
    ApiSubject(s): ApiSubject,
    Path((ns, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<OrderTreeQuery>,
) -> Result<axum::Json<ScopeTreeBody>, AppError> {
    let (a, order, base) = state
        .services
        .work_order_tree_target(&s, (&ns, &repo), number)
        .await?;
    let reference = q.reference.unwrap_or(base);
    let r = super::repos::resolve(&state, &s, &a, &reference).await?;
    let folder = super::repos::repo_path(q.path.as_deref())?;
    let folder = String::from_utf8_lossy(folder.as_bytes()).into_owned();
    let t = state
        .services
        .scope_tree(&a, &order, &r.commit, Some(&folder))
        .await?;
    Ok(axum::Json(ScopeTreeBody::new(reference, t)))
}

/// The open work orders assigned to the calling bot, oldest first, in the
/// repositories its token names (the pull API).
#[utoipa::path(get, path = "/api/v1/user/work-orders", tag = "work orders", security(("token" = ["work_orders:claim"])),
    responses((status = 200, body = Vec<OrderBody>), (status = 401, body = super::Problem), (status = 403, body = super::Problem)))]
pub async fn assigned_orders(
    State(state): State<AppState>,
    ApiUser(s): ApiUser,
) -> Result<axum::Json<Vec<OrderBody>>, AppError> {
    let list = state.services.assigned_work_orders(&s).await?;
    Ok(axum::Json(list.into_iter().map(Into::into).collect()))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders",
            Access::Resource,
            get(list_orders).post(create_order),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}",
            Access::Resource,
            get(get_order),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/tree",
            Access::Resource,
            get(get_order_tree),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/stop",
            Access::Resource,
            post(stop_order),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/claim",
            Access::Resource,
            post(claim_order),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/events",
            Access::Resource,
            get(list_events),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/plans",
            Access::Resource,
            get(list_plans).post(submit_plan),
        )
        .route_as(
            "/api/v1/repos/{ns}/{repo}/work-orders/{number}/plans/{version}/approve",
            Access::Resource,
            post(approve_plan),
        )
        .route_as(
            "/api/v1/user/work-orders",
            Access::Account,
            get(assigned_orders),
        )
}
