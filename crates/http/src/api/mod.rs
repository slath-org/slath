// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The REST API under `/api/v1`. It authenticates with bearer tokens only
//! and never reads cookies, so it has no CSRF surface. The OpenAPI document
//! is generated from these handlers ([`openapi`]) and committed as
//! `docs/api/openapi.json`.

pub mod agent_waits;
pub mod blocks;
pub mod bot_freeze;
pub mod bots;
pub mod budget;
pub mod change_briefs;
pub mod ci_artifacts;
pub mod ci_caches;
pub mod ci_changes;
pub mod ci_failures;
pub mod ci_logs;
pub mod ci_runs;
pub mod ci_settings;
pub mod ci_values;
pub mod code_search;
pub mod content_trust;
pub mod context_records;
pub mod instructions;
pub mod involvement;
pub mod issues;
pub mod labels;
pub mod landings;
pub mod mcp;
pub mod merge_queue;
pub mod merge_requests;
pub mod mr_groups;
pub mod mr_iteration;
pub mod mr_revisions;
pub mod mr_threads;
pub mod orgs;
pub mod outside;
pub mod projects;
pub mod releases;
pub mod reports;
pub mod repos;
pub mod request;
pub mod runners;
pub mod state;
pub mod statuses;
pub mod support;
pub mod tag_rules;
pub mod templates;
pub mod user;
pub mod webhooks;
pub mod work_orders;
pub mod workflows;

use axum::Router;
use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use slath_core::authz::Subject;
use utoipa::{OpenApi, ToSchema};

use self::request::Json;
use crate::AppState;
use crate::auth::bearer;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// What a job has to do to act for a bot. The same for every reason, so
/// that nobody learns which bots there are.
const WRONG_IDENTITY: &str = "This identity doesn’t act for a bot. It must be asked for with the \
    audience `work-orders:<bot>`, by a running job of the default branch, and the bot must trust \
    the job’s workflow.";

/// The subject of an API request: anonymous without `Authorization`, the
/// token's user with a valid bearer token. Any other `Authorization` value
/// (wrong scheme, unknown, revoked, or expired token) is rejected with 401.
#[derive(Debug, Clone)]
pub struct ApiSubject(pub Subject);

impl FromRequestParts<AppState> for ApiSubject {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(cached) = parts.extensions.get::<Self>() {
            return Ok(cached.clone());
        }
        if !parts.headers.contains_key(header::AUTHORIZATION) {
            return Ok(Self(Subject::Anonymous));
        }
        let token = bearer(&parts.headers).ok_or_else(|| {
            AppError::unauthenticated().detail("Use \"Authorization: Bearer <token>\".")
        })?;
        let subject = state
            .services
            .authenticate_token(token)
            .await?
            .ok_or_else(|| {
                let why = match slath_service::bot_workflows::is_identity(token) {
                    true => WRONG_IDENTITY,
                    false => "The token is invalid, expired, or revoked.",
                };
                AppError::unauthenticated().detail(why)
            })?;
        let s = Self(subject);
        parts.extensions.insert(s.clone());
        Ok(s)
    }
}

/// A signed-in API subject (401 for anonymous requests).
#[derive(Debug, Clone)]
pub struct ApiUser(pub Subject);

impl FromRequestParts<AppState> for ApiUser {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match ApiSubject::from_request_parts(parts, state).await?.0 {
            Subject::Anonymous => Err(AppError::unauthenticated()),
            s => Ok(Self(s)),
        }
    }
}

/// Who wrote a piece of user-generated text, relative to its repository
/// and as they stood when writing it. Objects with user-generated text
/// carry it next to `untrusted_content`, so agent harnesses can treat the
/// text as data and weigh it by its author. Least trusted first:
/// `anonymous` (no account), `outside_contributor` (signed in, no role),
/// `bot` (any bot account), `member` (read role or organization member),
/// `writer` (write role or higher). An edit by someone else keeps the less
/// trusted of the two. `code` is none of these: such text comes from the
/// files and programs of a commit, like the names and logs of CI jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextOrigin {
    Anonymous,
    OutsideContributor,
    Bot,
    Member,
    Writer,
    Code,
}

impl From<slath_core::origin::Origin> for TextOrigin {
    fn from(o: slath_core::origin::Origin) -> Self {
        use slath_core::origin::Origin;
        match o {
            Origin::Anonymous => Self::Anonymous,
            Origin::OutsideContributor => Self::OutsideContributor,
            Origin::Bot => Self::Bot,
            Origin::Member => Self::Member,
            Origin::Writer => Self::Writer,
        }
    }
}

impl TextOrigin {
    /// A stored label; anything unknown counts as the least trusted.
    #[must_use]
    pub fn parse(s: &str) -> Self {
        slath_core::origin::Origin::parse(s)
            .unwrap_or(slath_core::origin::Origin::Anonymous)
            .into()
    }
}

/// An RFC 9457 problem document. A `409` with a code of its own carries
/// the state it is about as extension members (for example `head_oid` and
/// `revision` with `head_moved`); they name only state you may read.
#[derive(Serialize, ToSchema)]
pub struct Problem {
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    /// Stable machine-readable code; branch on it, not on `detail`. A code
    /// you don't know means what its status means. The codes:
    /// `moved` 301; `bad_request` 400; `unauthenticated` 401; `forbidden`,
    /// `blocked` (by the repository's owner), and `sudo_required` 403; `not_found` 404; `method_not_allowed` 405;
    /// `conflict`, `idempotency_in_progress`, `head_moved`, `group_changed`,
    /// `ref_moved`, `busy`, `not_open`, `no_revision`, `not_reviewed`, `merge_conflicts`,
    /// `not_mergeable`, `suggestion_outdated`, `accountable`, `ended`,
    /// `budget`, `target`, `plan`, `version`, `approved`, `merge_queue`,
    /// `tag_moved`, `assets_differ`, `members_only`, `too_many_open`,
    /// `disclosure_missing`, and `report_changed` 409; `removed` 410; `payload_too_large` and `too_large` 413; `unsupported_media_type`
    /// 415; `range_not_satisfiable` 416; `validation_failed` and
    /// `idempotency_key_reused` 422; `rate_limited`, `too_many_waits`, and
    /// `new_account` (a limit for accounts made lately) 429; `internal` 500;
    /// `unavailable`, `maintenance`, `computing`, and `busy` 503.
    pub code: String,
    pub detail: Option<String>,
    pub errors: Option<Vec<ProblemField>>,
    pub request_id: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProblemField {
    pub field: String,
    pub code: String,
    pub message: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Version {
    pub version: String,
    pub api: String,
}

/// Server version and API generation.
#[utoipa::path(get, path = "/api/v1/version", tag = "meta", responses((status = 200, body = Version)))]
pub async fn version() -> Json<Version> {
    Json(Version {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        api: "v1".to_owned(),
    })
}

async fn fallback() -> AppError {
    AppError::not_found()
}

struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
        let c = openapi.components.get_or_insert_with(Default::default);
        c.add_security_scheme(
            "token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some("A personal access token (slath_pat_…)"))
                    .build(),
            ),
        );
    }
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Slath API", description = "The Slath REST API. Authenticate with `Authorization: Bearer <personal access token>`. Errors are RFC 9457 problem documents. Mutating requests accept an `Idempotency-Key` header."),
    paths(
        version,
        user::current_user,
        user::list_keys, user::add_key, user::remove_key,
        user::list_tokens, user::create_token, user::revoke_token,
        user::list_starred, user::star, user::unstar,
        user::list_work_merge_requests, user::list_work_issues,
        bots::list_user_bots, bots::create_user_bot, bots::list_org_bots, bots::create_org_bot, bots::get_bot, bots::update_bot,
        bots::list_bot_tokens, bots::create_bot_token, bots::revoke_bot_token, bots::list_bot_keys, bots::add_bot_key, bots::remove_bot_key, bots::stop_bot, bots::start_bot, bots::bot_overview, bot_freeze::get_org_freeze, bot_freeze::freeze_org, bot_freeze::unfreeze_org, bot_freeze::get_instance_freeze, bot_freeze::freeze_instance, bot_freeze::unfreeze_instance,
        orgs::list_orgs, orgs::create_org, orgs::get_org, orgs::update_org,
        orgs::list_members, orgs::get_member, orgs::put_member, orgs::delete_member,
        blocks::list_blocks, blocks::put_block, blocks::delete_block, blocks::list_org_blocks, blocks::put_org_block, blocks::delete_org_block,
        outside::accept_mr, outside::list_trusted, outside::put_trusted, outside::delete_trusted,
        outside::list_org_trusted, outside::put_org_trusted, outside::delete_org_trusted,
        code_search::search_code,
        repos::list_repos, repos::create_repo, repos::get_repo, repos::update_repo, repos::delete_repo,
        repos::create_fork, repos::get_fork, repos::sync_fork,
        repos::list_branches, repos::list_tags, repos::list_commits, repos::get_commit, repos::get_commit_diff, repos::get_commit_patch, repos::get_tree, repos::get_blob,
        repos::list_collaborators, repos::put_collaborator, repos::delete_collaborator,
        repos::list_protections, repos::post_protection, repos::delete_protection, tag_rules::list_tag_rules, tag_rules::post_tag_rule, tag_rules::delete_tag_rule, repos::get_sensitive_paths, repos::put_sensitive_paths, repos::get_path_classes, projects::list_projects, projects::get_project, projects::watch_project, projects::unwatch_project, templates::get_templates, repos::get_owners, repos::propose_owners,
        repos::list_deploy_keys, repos::add_deploy_key, repos::remove_deploy_key,
        releases::list_releases, releases::create_release, releases::get_release, releases::latest_release, releases::release_of_tag,
        releases::update_release, releases::delete_release, releases::put_asset, releases::get_asset, releases::delete_asset,
        releases::publish_release, releases::withdraw_release,
        reports::list_reports, reports::create_report, reports::get_report, reports::update_report,
        reports::list_report_comments, reports::create_report_comment, reports::update_report_comment, reports::delete_report_comment,
        reports::list_report_people, reports::add_report_person, reports::remove_report_person,
        reports::add_report_file, reports::get_report_file, reports::publish_report,
        issues::list_issues, issues::create_issue, issues::get_issue, issues::update_issue,
        issues::list_comments, issues::create_comment, issues::update_comment, issues::delete_comment,
        merge_requests::list_mrs, merge_requests::create_mr, merge_requests::get_mr, merge_requests::get_mr_diff, merge_requests::get_mr_patch, merge_requests::update_mr,
        merge_requests::list_mr_comments, merge_requests::create_mr_comment,
        merge_requests::get_stack, merge_requests::bind_change,
        merge_requests::list_reviews, merge_requests::create_review, merge_requests::put_reviewers,
        merge_requests::get_mergeability, merge_requests::merge, merge_requests::update_branch, merge_requests::accountable_step, merge_requests::put_auto_merge, merge_queue::get_merge_queue, merge_queue::queue_mr, merge_queue::unqueue_mr, merge_requests::apply_suggestions, merge_requests::checkout, merge_requests::get_inventory, merge_requests::get_facts, involvement::get_involvement, involvement::disclose_ai, merge_requests::delete_auto_merge, merge_requests::get_ledger,
        statuses::create_status, statuses::list_statuses,
        mr_revisions::list_revisions, mr_revisions::get_interdiff, mr_iteration::get_iteration, instructions::get_instructions, instructions::get_mr_instructions,
        change_briefs::create_brief, change_briefs::list_briefs, change_briefs::create_mr_brief, change_briefs::list_mr_briefs,
        work_orders::create_order, work_orders::list_orders, work_orders::get_order, work_orders::get_order_tree, work_orders::stop_order, work_orders::list_events, work_orders::claim_order, work_orders::assigned_orders, work_orders::list_plans, work_orders::submit_plan, work_orders::approve_plan, state::get_mr_state, state::get_order_state,
        context_records::create_record, context_records::import_entire, context_records::list_records, context_records::get_record, context_records::delete_record,
        mr_groups::get_group, mr_groups::put_group, mr_groups::delete_group, mr_groups::merge_group,
        landings::list_landings, landings::landing_outcomes, landings::review_landing, landings::revert_landing,
        mr_threads::list_threads, mr_threads::create_thread, mr_threads::reply, mr_threads::update_thread, mr_threads::mark_addressed, mr_threads::clear_addressed,
        workflows::check_workflows, ci_runs::list_runs, ci_runs::get_run, ci_logs::get_job_log, ci_failures::list_failed_jobs, ci_changes::list_ci_changes, ci_artifacts::get_artifact, ci_artifacts::delete_artifact, ci_caches::list_caches, ci_caches::delete_caches, ci_caches::delete_cache, ci_runs::cancel_run, ci_runs::approve_run, ci_runs::run_trusted, ci_runs::rerun_run, ci_runs::dispatch_run,
        ci_settings::get_ci_settings, ci_settings::update_ci_settings,
        ci_values::list_repo_ci_secrets, ci_values::set_repo_ci_secret, ci_values::delete_repo_ci_secret,
        ci_values::list_repo_ci_variables, ci_values::set_repo_ci_variable, ci_values::delete_repo_ci_variable,
        ci_values::list_org_ci_secrets, ci_values::set_org_ci_secret, ci_values::delete_org_ci_secret,
        ci_values::list_org_ci_variables, ci_values::set_org_ci_variable, ci_values::delete_org_ci_variable,
        runners::register_repo_runner, runners::register_org_runner, runners::register_instance_runner,
        runners::list_repo_runners, runners::update_repo_runner, runners::delete_repo_runner,
        runners::list_org_runners, runners::update_org_runner, runners::delete_org_runner,
        runners::list_instance_runners, runners::update_instance_runner, runners::delete_instance_runner,
        labels::list_labels, labels::create_label, labels::update_label, labels::delete_label,
        labels::list_milestones, labels::create_milestone, labels::update_milestone, labels::delete_milestone,
        crate::attachments::api_upload, crate::attachments::api_serve, crate::attachments::api_remove, crate::references::api_references,
        crate::ui::notifications::api_list, crate::ui::notifications::api_patch,
        crate::ui::search::api_issues, crate::ui::search::api_merge_requests,
        crate::ui::search::api_repos,
        crate::ui::import::api_import, crate::ui::import::api_report,
        webhooks::list_repo_webhooks, webhooks::create_repo_webhook, webhooks::get_repo_webhook, webhooks::update_repo_webhook, webhooks::delete_repo_webhook,
        webhooks::ping_repo_webhook, webhooks::list_repo_deliveries, webhooks::get_repo_delivery, webhooks::redeliver_repo_delivery,
        webhooks::list_org_webhooks, webhooks::create_org_webhook, webhooks::get_org_webhook, webhooks::update_org_webhook, webhooks::delete_org_webhook,
        webhooks::ping_org_webhook, webhooks::list_org_deliveries, webhooks::get_org_delivery, webhooks::redeliver_org_delivery,
    ),
    components(schemas(Problem, ProblemField)),
    modifiers(&SecurityAddon),
    tags((name = "meta"), (name = "user"), (name = "bots"), (name = "orgs"), (name = "repos"), (name = "releases"), (name = "issues"), (name = "reports"), (name = "merge requests"), (name = "statuses"), (name = "webhooks"), (name = "work orders"), (name = "ci"))
)]
pub struct ApiDoc;

/// The OpenAPI document.
#[must_use]
pub fn openapi() -> utoipa::openapi::OpenApi {
    let mut doc = ApiDoc::openapi();
    doc.info.version = "v1".to_owned();
    doc
}

/// `GET /api/v1/openapi.json`.
async fn openapi_json() -> Response {
    Json(openapi()).into_response()
}

pub fn router() -> Router<AppState> {
    use axum::routing::{any, get};
    Router::new()
        .route_as("/api/v1/version", Access::Public, get(version))
        .route_as("/api/v1/openapi.json", Access::Public, get(openapi_json))
        .merge(user::router())
        .merge(bots::router())
        .merge(bot_freeze::router())
        .merge(blocks::router())
        .merge(outside::router())
        .merge(orgs::router())
        .merge(repos::router())
        .merge(code_search::router())
        .merge(projects::router())
        .merge(tag_rules::router())
        .merge(templates::router())
        .merge(releases::router())
        .merge(reports::router())
        .merge(issues::router())
        .merge(merge_requests::router())
        .merge(statuses::router())
        .merge(mr_revisions::router())
        .merge(mr_iteration::router())
        .merge(instructions::router())
        .merge(involvement::router())
        .merge(mr_groups::router())
        .merge(change_briefs::router())
        .merge(work_orders::router())
        .merge(state::router())
        .merge(context_records::router())
        .merge(mr_threads::router())
        .merge(workflows::router())
        .merge(ci_runs::router())
        .merge(ci_failures::router())
        .merge(ci_changes::router())
        .merge(ci_logs::router())
        .merge(ci_artifacts::router())
        .merge(ci_caches::router())
        .merge(landings::router())
        .merge(merge_queue::router())
        .merge(ci_settings::router())
        .merge(ci_values::router())
        .merge(runners::router())
        .merge(labels::router())
        .merge(crate::attachments::api_router())
        .merge(crate::references::api_router())
        .merge(crate::ui::notifications::api_router())
        .merge(crate::ui::search::api_router())
        .merge(crate::ui::import::api_router())
        .merge(webhooks::router())
        .merge(mcp::router())
        .route_as("/api/{*rest}", Access::Public, any(fallback))
}
