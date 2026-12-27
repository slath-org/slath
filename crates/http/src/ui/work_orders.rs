// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Work orders in the web UI: **Delegate to a bot** on an issue or a
//! merge request (`…/delegate`), the order's page (`…/work-orders/{n}`)
//! with its merge requests and events, and **Stop order**. Everything
//! works without JavaScript.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use serde::Deserialize;
use slath_core::authz::Subject;
use slath_core::origin::ContentTrust;
use slath_service::plans::{Criterion, NewPlanInput, PlanMode, PlanView};
use slath_service::work_orders::{NewOrder, TargetRef};
use slath_service::{FieldError, ServiceError};

use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, Time, Who, render};
use crate::AppState;
use crate::auth::{MaybeSession, RequireSession};
use crate::error::AppError;
use crate::routes::{Access, RouteExt};
use slath_service::repos::RepoAccess;

/// An order's end reason, or `open`, as the pages say it.
fn state_text(o: &slath_db::work_orders::WorkOrder) -> &'static str {
    match o.end_reason.as_deref() {
        None => "Open",
        Some("merged") => "Merged",
        Some("closed") => "Closed",
        Some("expired") => "Expired",
        Some("stopped") => "Stopped",
        Some(_) => "Ended",
    }
}

/// Why a stopped order stopped when no person stopped it.
fn cause_text(o: &slath_db::work_orders::WorkOrder) -> Option<&'static str> {
    match o.end_cause.as_deref() {
        Some("bot") => Some("Its bot can no longer write to this repository."),
        Some("creator") => Some("The person who delegated it no longer has write access."),
        _ => None,
    }
}

/// The state label's class and icon for an order, as on other pages:
/// open, merged, or (for every other end) closed.
fn state_look(o: &slath_db::work_orders::WorkOrder) -> (&'static str, &'static str) {
    match o.end_reason.as_deref() {
        None => ("open", "circle-dot"),
        Some("merged") => ("merged", "git-merge"),
        Some("expired") => ("closed", "clock"),
        Some("stopped") => ("closed", "circle-x"),
        Some(_) => ("closed", "circle-check"),
    }
}

/// The details column's work order section of an issue or merge request:
/// its newest order, or the link to delegate it.
pub struct Side {
    /// The order's page, number, bot, and state.
    pub order: Option<(String, i32, Who, &'static str)>,
    /// Opens the delegate form, for those who may (no open order, the
    /// target open, and a bot that could take it).
    pub delegate: Option<String>,
    /// Where the order's plan stands, in words, when it asks for one.
    pub plan: Option<String>,
}

/// The section for issue or merge request `target` (`kind` is `issues` or
/// `merge-requests`), or `None` when there's nothing to show.
pub async fn side(
    state: &AppState,
    subject: &Subject,
    a: &RepoAccess,
    (kind, number, id): (&str, i32, uuid::Uuid),
    open: bool,
) -> Result<Option<Side>, AppError> {
    let (issue, mr) = if kind == "issues" {
        (Some(id), None)
    } else {
        (None, Some(id))
    };
    let latest = state.services.latest_work_order(a, issue, mr).await?;
    let (ns, repo) = (&a.repo.namespace, &a.repo.name);
    let busy = latest.as_ref().is_some_and(|o| o.order.state == "open");
    let delegate = (open && !busy && state.services.may_delegate(subject, a).await?)
        .then(|| format!("/{ns}/{repo}/{kind}/{number}/delegate"));
    let plan = latest.as_ref().and_then(|v| plan_words(&v.order, v.plans));
    let order = latest.map(|v| {
        (
            format!("/{ns}/{repo}/work-orders/{}", v.order.number),
            v.order.number,
            Who::account(Some(v.bot.clone())),
            state_text(&v.order),
        )
    });
    Ok((order.is_some() || delegate.is_some()).then_some(Side {
        order,
        delegate,
        plan,
    }))
}

/// The details column's Plan panel of a merge request of a work order:
/// the approved plan's criteria, each with its evidence.
pub struct PlanPanel {
    /// The order's page, its number, and the plan's version.
    pub href: String,
    pub order: i32,
    pub version: i32,
    /// Each criterion's text, evidence chip, what its check says, and
    /// its tone: `done` passed, `blocking` failed, `waiting` no result
    /// yet, `unknown` only claimed (no check).
    pub criteria: Vec<CriterionRow>,
    /// The criteria by tone, as a bar (Weave: ReadinessBar).
    pub(crate) bar: super::projects::ReadinessBar,
}

/// One criterion of the Plan panel.
pub struct CriterionRow {
    pub text: String,
    pub chip: Option<&'static str>,
    pub note: String,
    pub tone: &'static str,
}

/// The Plan panel of `m`, given its head's `statuses`; `None` unless its
/// order has an approved plan with criteria.
pub async fn plan_panel(
    state: &AppState,
    a: &RepoAccess,
    m: &slath_db::merge_requests::MergeRequest,
    statuses: &[super::StatusRow],
) -> Result<Option<PlanPanel>, AppError> {
    let Some((order, v)) = state.services.mr_approved_plan(m).await? else {
        return Ok(None);
    };
    if v.criteria.is_empty() {
        return Ok(None);
    }
    let criteria: Vec<CriterionRow> = v
        .criteria
        .iter()
        .map(|c| {
            let text = slath_markup::reveal_hidden(&c.text).into_owned();
            let (chip, note, tone) = match &c.context {
                None => (Some("Claimed"), String::new(), "unknown"),
                Some(ctx) => match statuses.iter().find(|s| &s.context == ctx) {
                    Some(s) => {
                        let (word, tone) = match s.state.as_str() {
                            "success" => ("passed", "done"),
                            "failure" => ("failed", "blocking"),
                            "error" => ("error", "blocking"),
                            "skipped" => ("skipped", "unknown"),
                            "neutral" => ("neutral", "unknown"),
                            _ => ("pending", "waiting"),
                        };
                        (Some("Reported"), format!("{ctx}: {word}"), tone)
                    }
                    None => (None, format!("{ctx}: no status yet"), "waiting"),
                },
            };
            CriterionRow {
                text,
                chip,
                note,
                tone,
            }
        })
        .collect();
    let count = |tone: &str| {
        i64::try_from(criteria.iter().filter(|c| c.tone == tone).count()).unwrap_or(i64::MAX)
    };
    let bar = super::projects::ReadinessBar::of(&[
        ("done", count("done"), "passed"),
        ("blocking", count("blocking"), "failed"),
        ("waiting", count("waiting"), "waiting"),
        ("unknown", count("unknown"), "claimed only"),
    ]);
    Ok(Some(PlanPanel {
        href: format!(
            "/{}/{}/work-orders/{order}#plan-v{}",
            a.repo.namespace, a.repo.name, v.plan.version
        ),
        order,
        version: v.plan.version,
        criteria,
        bar,
    }))
}

/// Where an order's plan stands, in words; `None` when it asks for none.
fn plan_words(
    o: &slath_db::work_orders::WorkOrder,
    plans: slath_service::plans::PlanState,
) -> Option<String> {
    if o.plan == PlanMode::None.as_str() && plans.newest.is_none() {
        return None;
    }
    Some(match (plans.waiting(), plans.approved) {
        (Some(v), _) => format!("plan v{v} waiting for approval"),
        (None, Some(v)) => format!("plan v{v} approved"),
        (None, None) if o.plan == PlanMode::Required.as_str() => "waiting for a plan".to_owned(),
        (None, None) => "no plan yet".to_owned(),
    })
}

/// A plan version as the order's page shows it.
struct PlanShown {
    version: i32,
    author: Who,
    created: Time,
    approach: String,
    paths: Vec<String>,
    tests: Vec<String>,
    /// Each criterion's text and status context.
    criteria: Vec<(String, Option<String>)>,
    questions: Option<String>,
    approved: Option<(Who, Time)>,
}

impl From<&PlanView> for PlanShown {
    fn from(v: &PlanView) -> Self {
        let p = &v.plan;
        let reveal = |t: &str| slath_markup::reveal_hidden(t).into_owned();
        Self {
            version: p.version,
            author: Who::account(v.author.clone()),
            created: p.created_at.into(),
            approach: reveal(&p.approach),
            paths: p.paths.clone(),
            tests: p.tests.clone(),
            criteria: v
                .criteria
                .iter()
                .map(|c| (reveal(&c.text), c.context.clone()))
                .collect(),
            questions: p.questions.as_deref().map(reveal),
            approved: p
                .approved_at
                .map(|t| (Who::account(v.approver.clone()), t.into())),
        }
    }
}

/// The plan form, every field as typed.
#[derive(Deserialize, Default, Clone)]
struct PlanForm {
    #[serde(default)]
    approach: String,
    /// One glob per line.
    #[serde(default)]
    paths: String,
    #[serde(default)]
    tests: String,
    /// One criterion per line; `[context] text` names its status context.
    #[serde(default)]
    criteria: String,
    #[serde(default)]
    questions: String,
}

impl PlanForm {
    /// The form filled with `v`, to start the next version from it.
    fn from_view(v: &PlanView) -> Self {
        let p = &v.plan;
        Self {
            approach: p.approach.clone(),
            paths: p.paths.join("\n"),
            tests: p.tests.join("\n"),
            criteria: v
                .criteria
                .iter()
                .map(|c| match &c.context {
                    Some(ctx) => format!("[{ctx}] {}", c.text),
                    None => c.text.clone(),
                })
                .collect::<Vec<_>>()
                .join("\n"),
            questions: p.questions.clone().unwrap_or_default(),
        }
    }

    fn input(&self) -> NewPlanInput {
        NewPlanInput {
            approach: self.approach.clone(),
            paths: lines(&self.paths),
            tests: lines(&self.tests),
            criteria: lines(&self.criteria)
                .into_iter()
                .map(|l| criterion(&l))
                .collect(),
            questions: Some(self.questions.clone()),
        }
    }
}

/// A criterion line: `[context] text`, or just the text.
fn criterion(line: &str) -> Criterion {
    if let Some(rest) = line.strip_prefix('[')
        && let Some((ctx, text)) = rest.split_once(']')
        && !ctx.trim().is_empty()
    {
        return Criterion {
            text: text.trim().to_owned(),
            context: Some(ctx.trim().to_owned()),
        };
    }
    Criterion {
        text: line.to_owned(),
        context: None,
    }
}

#[derive(Template)]
#[template(path = "repo/work_order.html")]
struct OrderPage {
    ctx: PageCtx,
    header: RepoHeader,
    number: i32,
    state: &'static str,
    /// The state label's class (`open`, `merged`, `closed`) and icon.
    state_look: (&'static str, &'static str),
    /// The target's link and words ("issue #3: Fix the parser").
    target: (String, String),
    bot: Who,
    creator: Who,
    created: Time,
    prefix: String,
    goal: String,
    instructions: Option<String>,
    scope: Vec<String>,
    required_checks: Vec<String>,
    reviewers: Vec<String>,
    /// Whose text the task token reads, as the form says it.
    reads: &'static str,
    /// Used and allowed: revisions, minutes of CI, open merge requests.
    revisions: (i64, i32),
    ci_minutes: (i64, i32),
    open_mrs: (usize, i32),
    ends: Time,
    /// When it ended, by whom, and why when no person stopped it.
    ended: Option<(Time, Option<Who>, Option<&'static str>)>,
    /// Each merge request's link, number, title, and state.
    mrs: Vec<(String, i32, String, String)>,
    /// Each event's time, action, decision, rule, target, and actor.
    events: Vec<EventRow>,
    /// Where Stop posts, for those who may stop it.
    stop: Option<String>,
    /// Whether the order asks for a plan or has one: the Plan section.
    plans_shown: bool,
    /// `required` without an approved version: pushes wait.
    pushes_wait: bool,
    /// The newest version, and the older ones, newest first.
    plan: Option<PlanShown>,
    earlier: Vec<PlanShown>,
    /// The approved version that applies while the newest waits.
    applies: Option<i32>,
    /// Where Approve posts, with the version, for those who may.
    approve: Option<(String, i32)>,
    /// Where the plan form posts, for those who may write one; its fields
    /// and errors, and whether it starts open.
    write: Option<String>,
    plan_form: PlanForm,
    errors: Vec<FieldError>,
}

impl OrderPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

async fn page(
    State(state): State<AppState>,
    ctx: PageCtx,
    session: MaybeSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    order_page(&state, ctx, &session.subject(), (&ns, &repo, n), None).await
}

async fn order_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    (ns, repo, n): (&str, &str, i32),
    form: Option<(PlanForm, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let subject = subject.clone();
    let (ns, repo) = (ns.to_owned(), repo.to_owned());
    let (a, v, mrs, revisions) = state
        .services
        .work_order_page(&subject, (&ns, &repo), n)
        .await?;
    let events = state
        .services
        .work_order_events(&subject, (&ns, &repo), n, 0, 200)
        .await?;
    let o = &v.order;
    let target = if o.issue_id.is_some() {
        (
            format!("/{ns}/{repo}/issues/{}", v.target_number),
            format!("issue #{}: {}", v.target_number, v.target_title),
        )
    } else {
        (
            format!("/{ns}/{repo}/merge-requests/{}", v.target_number),
            format!("merge request !{}: {}", v.target_number, v.target_title),
        )
    };
    let open = o.state == "open";
    let may_stop = open
        && matches!(&subject, Subject::User { .. })
        && state.services.may_stop_work_order(&subject, &a, &v).await;
    let plans = state
        .services
        .work_order_plans(&subject, (&ns, &repo), n)
        .await?;
    let may_plan = slath_service::Services::may_plan(&subject, &a, o);
    let newest = plans.last();
    let approve = newest
        .filter(|p| may_plan && p.plan.approved_at.is_none())
        .map(|p| {
            (
                format!(
                    "/{ns}/{repo}/work-orders/{n}/plans/{}/approve",
                    p.plan.version
                ),
                p.plan.version,
            )
        });
    let failed = form.is_some();
    let (plan_form, errors) = form.unwrap_or_else(|| {
        (
            newest.map(PlanForm::from_view).unwrap_or_default(),
            Vec::new(),
        )
    });
    let page = OrderPage {
        plans_shown: o.plan != PlanMode::None.as_str() || !plans.is_empty(),
        pushes_wait: open && o.plan == PlanMode::Required.as_str() && v.plans.approved.is_none(),
        plan: newest.map(PlanShown::from),
        earlier: plans.iter().rev().skip(1).map(PlanShown::from).collect(),
        applies: v.plans.waiting().and(v.plans.approved),
        approve,
        write: may_plan.then(|| format!("/{ns}/{repo}/work-orders/{n}/plans")),
        plan_form,
        errors,
        header: RepoHeader::load(state, &a, &subject, "issues").await,
        number: o.number,
        state: state_text(o),
        state_look: state_look(o),
        target,
        bot: Who::account(Some(v.bot.clone())),
        creator: Who::account(v.creator.clone()),
        created: o.created_at.into(),
        prefix: v.branch_prefix(),
        goal: slath_markup::reveal_hidden(&o.goal).into_owned(),
        instructions: o
            .instructions
            .as_deref()
            .map(|i| slath_markup::reveal_hidden(i).into_owned()),
        scope: o.scope.clone(),
        required_checks: o.required_checks.clone(),
        reviewers: v.reviewers.clone(),
        reads: TRUST_CHOICES
            .iter()
            .find(|c| c.0 == o.content_trust)
            .map_or("Writers", |c| c.1),
        revisions: (revisions, o.max_revisions),
        ci_minutes: (v.used_ci_minutes, o.max_ci_minutes),
        open_mrs: (
            mrs.iter().filter(|m| m.state == "open").count(),
            o.max_open_mrs,
        ),
        ends: o.expires_at.into(),
        ended: o.ended_at.map(|t| {
            (
                t.into(),
                v.ended_by.clone().map(|n| Who::account(Some(n))),
                cause_text(o),
            )
        }),
        mrs: mrs
            .iter()
            .map(|m| {
                (
                    format!("/{ns}/{repo}/merge-requests/{}", m.number),
                    m.number,
                    m.title.clone(),
                    m.state.clone(),
                )
            })
            .collect(),
        events: events
            .into_iter()
            .map(|(e, actor)| EventRow {
                delivered: e.detail.as_ref().and_then(delivered),
                at: e.created_at.into(),
                action: e.action,
                decision: if e.decision == "allowed" {
                    "Allowed"
                } else {
                    "Denied"
                },
                rule: e.policy.unwrap_or_default(),
                target: e.target.unwrap_or_default(),
                who: Who::account(actor),
            })
            .collect(),
        stop: may_stop.then(|| format!("/{ns}/{repo}/work-orders/{n}/stop")),
        ctx,
    };
    let mut res = render(&page);
    if failed {
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    }
    Ok(res)
}

/// One event of the order.
struct EventRow {
    at: Time,
    action: String,
    decision: &'static str,
    rule: String,
    target: String,
    who: Who,
    /// For a delivery of instructions, what was delivered, in words.
    delivered: Option<String>,
}

/// "Instructions delivered from main at 3f2a1c9: AGENTS.md, CLAUDE.md".
fn delivered(detail: &serde_json::Value) -> Option<String> {
    let branch = detail.get("branch")?.as_str()?;
    let commit = detail.get("commit")?.as_str()?;
    let files: Vec<&str> = detail
        .get("files")?
        .as_array()?
        .iter()
        .filter_map(|f| f.get("path")?.as_str())
        .collect();
    let short = commit.get(..7).unwrap_or(commit);
    Some(if files.is_empty() {
        format!("No instruction files on {branch} at {short}")
    } else {
        format!(
            "Instructions delivered from {branch} at {short}: {}",
            files.join(", ")
        )
    })
}

async fn write_plan(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<PlanForm>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    match state
        .services
        .submit_work_order_plan(&s.subject, (&ns, &repo), n, &f.input())
        .await
    {
        Ok(p) => Ok(Redirect::to(&format!(
            "/{ns}/{repo}/work-orders/{n}#plan-v{}",
            p.plan.version
        ))
        .into_response()),
        Err(ServiceError::Invalid(errors)) => {
            // The service names fields by JSON pointer; the form by name,
            // so each list's errors go to its field.
            let errors = errors
                .into_iter()
                .map(|e| {
                    let field = e
                        .field
                        .trim_start_matches('/')
                        .split('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    FieldError { field, ..e }
                })
                .collect();
            order_page(&state, ctx, &s.subject, (&ns, &repo, n), Some((f, errors))).await
        }
        Err(e) => Err(e.into()),
    }
}

async fn approve_plan(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, version)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    let version: i32 = version.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .approve_work_order_plan(&s.subject, (&ns, &repo), n, version)
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/work-orders/{n}#plan-v{version}")).into_response())
}

async fn stop(
    State(state): State<AppState>,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    state
        .services
        .stop_work_order(&s.subject, (&ns, &repo), n)
        .await?;
    Ok(Redirect::to(&format!("/{ns}/{repo}/work-orders/{n}")).into_response())
}

#[derive(Template)]
#[template(path = "repo/work_order_delegate.html")]
struct DelegatePage {
    ctx: PageCtx,
    header: RepoHeader,
    /// "issue #3" or "merge request !4", and its title.
    target: String,
    title: String,
    action: String,
    back: String,
    bots: Vec<String>,
    f: DelegateForm,
    /// The limits group opens when one of its fields has an error.
    limits_open: bool,
    /// Why content trust would withhold the target merge request, if it
    /// would: the form then asks to let the bot read everything.
    withheld: Option<String>,
    /// That the target merge request changes agent instruction files.
    instructions: Option<String>,
    trust_choices: &'static [(&'static str, &'static str, &'static str)],
    plan_choices: &'static [(&'static str, &'static str, &'static str)],
    errors: Vec<FieldError>,
}

impl DelegatePage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }
}

/// The delegate form, every field as typed.
#[derive(Deserialize, Default, Clone)]
struct DelegateForm {
    #[serde(default)]
    bot: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    instructions: String,
    /// One path glob per line.
    #[serde(default)]
    scope: String,
    #[serde(default)]
    max_revisions: String,
    #[serde(default)]
    max_open_mrs: String,
    #[serde(default)]
    max_ci_minutes: String,
    #[serde(default)]
    expires_in_days: String,
    /// One status context per line.
    #[serde(default)]
    required_checks: String,
    /// Names, separated by commas.
    #[serde(default)]
    reviewers: String,
    /// `members`, `writers`, or `all`.
    #[serde(default)]
    content_trust: String,
    /// Checked to read everything of a merge request content trust would
    /// withhold.
    #[serde(default)]
    read_all: Option<String>,
    /// `none`, `optional`, or `required`; the repository's default to start.
    #[serde(default)]
    plan: String,
}

/// The content trust choices, as the form says them.
const TRUST_CHOICES: [(&str, &str, &str); 3] = [
    (
        "members",
        "Members",
        "People and bots with a role here or in the organization.",
    ),
    ("writers", "Writers", "People and bots with write access."),
    (
        "all",
        "Everyone",
        "Outside contributors too: the bot may follow what they wrote.",
    ),
];

/// The plan choices, as the forms say them.
pub const PLAN_CHOICES: [(&str, &str, &str); 3] = [
    ("none", "No plan", "The bot starts at once."),
    (
        "optional",
        "Plan welcome",
        "The bot can submit a plan for you to read; nothing waits for it.",
    ),
    (
        "required",
        "Approved plan first",
        "The bot can't push until a person with write access approves its plan.",
    ),
];

const LIMIT_FIELDS: &[&str] = &[
    "content_trust",
    "plan",
    "scope",
    "max_revisions",
    "max_ci_minutes",
    "max_open_mrs",
    "expires_in_days",
    "required_checks",
    "reviewers",
];

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A number field: empty is the default; anything else must be a number.
fn number<T: std::str::FromStr>(field: &str, v: &str, errors: &mut Vec<FieldError>) -> Option<T> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    v.parse().map_or_else(
        |_| {
            errors.push(FieldError::new(field, "invalid", "Enter a whole number."));
            None
        },
        Some,
    )
}

/// The target from the path: `issues` or `merge-requests`, and its number.
fn target_of(kind: &str, n: &str) -> Result<TargetRef, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    match kind {
        "issues" => Ok(TargetRef::Issue(n)),
        "merge-requests" => Ok(TargetRef::MergeRequest(n)),
        _ => Err(AppError::not_found()),
    }
}

async fn delegate_page(
    state: &AppState,
    ctx: PageCtx,
    subject: &Subject,
    (ns, repo, kind, target): (&str, &str, &str, TargetRef),
    form: Option<(DelegateForm, Vec<FieldError>)>,
) -> Result<Response, AppError> {
    let (a, label, title, mr) = match target {
        TargetRef::Issue(n) => {
            let (a, i) = state.services.issue(subject, ns, repo, n).await?;
            (a, format!("issue #{n}"), i.title, None)
        }
        TargetRef::MergeRequest(n) => {
            let (a, m) = state.services.mr(subject, ns, repo, n).await?;
            (a, format!("merge request !{n}"), m.title.clone(), Some(m))
        }
    };
    if !state.services.may_delegate(subject, &a).await? {
        return Err(AppError::not_found());
    }
    let bots = state.services.order_bots(&a).await?;
    let n = match target {
        TargetRef::Issue(n) | TargetRef::MergeRequest(n) => n,
    };
    let back = format!("/{ns}/{repo}/{kind}/{n}");
    let (f, errors) = form.unwrap_or_else(|| {
        (
            DelegateForm {
                bot: bots.first().cloned().unwrap_or_default(),
                goal: title.clone(),
                plan: a.repo.work_order_plan.clone(),
                ..DelegateForm::default()
            },
            Vec::new(),
        )
    });
    let withheld = match target {
        TargetRef::MergeRequest(n) => state
            .services
            .withheld_under(&a, n, slath_core::origin::ContentTrust::Members)
            .await?
            .map(|o| {
                format!(
                    "This merge request has code or text from {}. Content trust would \
                     withhold it from the bot, unless you let the bot read everything.",
                    slath_service::work_orders::withheld_who(o)
                )
            }),
        TargetRef::Issue(_) => None,
    };
    // Agents get instruction files from the target branch, but their own
    // tools read the checkout, which has the merge request's.
    let instructions = match &mr {
        Some(m) => {
            let paths = state.services.mr_changed_instructions(&a, m).await?;
            (!paths.is_empty()).then(|| {
                format!(
                    "This merge request changes agent instructions ({}). The bot gets them as \
                     they stand on {}, and commands that restore them in its checkout.",
                    paths.join(", "),
                    m.target_branch
                )
            })
        }
        None => None,
    };
    let limits_open = withheld.is_none()
        && errors
            .iter()
            .any(|e| LIMIT_FIELDS.contains(&e.field.as_str()));
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let mut res = render(&DelegatePage {
        header: RepoHeader::load(
            state,
            &a,
            subject,
            if kind == "issues" {
                "issues"
            } else {
                "merge-requests"
            },
        )
        .await,
        target: label,
        title,
        action: format!("{back}/delegate"),
        back,
        bots,
        f,
        limits_open,
        withheld,
        instructions,
        trust_choices: &TRUST_CHOICES,
        plan_choices: &PLAN_CHOICES,
        errors,
        ctx,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn show_delegate(
    state: &AppState,
    ctx: PageCtx,
    s: &slath_service::sessions::Session,
    (ns, repo, kind, n): (&str, &str, &str, &str),
) -> Result<Response, AppError> {
    let target = target_of(kind, n)?;
    delegate_page(state, ctx, &s.subject, (ns, repo, kind, target), None).await
}

async fn show_issue_delegate(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    show_delegate(&state, ctx, &s, (&ns, &repo, "issues", &n)).await
}

async fn show_mr_delegate(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    show_delegate(&state, ctx, &s, (&ns, &repo, "merge-requests", &n)).await
}

async fn issue_delegate(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<DelegateForm>,
) -> Result<Response, AppError> {
    delegate(state, ctx, s, (ns, repo, "issues".to_owned(), n), f).await
}

async fn mr_delegate(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    Form(f): Form<DelegateForm>,
) -> Result<Response, AppError> {
    delegate(state, ctx, s, (ns, repo, "merge-requests".to_owned(), n), f).await
}

async fn delegate(
    state: AppState,
    ctx: PageCtx,
    s: slath_service::sessions::Session,
    (ns, repo, kind, n): (String, String, String, String),
    f: DelegateForm,
) -> Result<Response, AppError> {
    let target = target_of(&kind, &n)?;
    let mut errors = Vec::new();
    let order = NewOrder {
        target,
        bot: f.bot.clone(),
        goal: f.goal.clone(),
        instructions: Some(f.instructions.clone()),
        scope: lines(&f.scope),
        max_revisions: number("max_revisions", &f.max_revisions, &mut errors),
        max_ci_minutes: number("max_ci_minutes", &f.max_ci_minutes, &mut errors),
        max_open_mrs: number("max_open_mrs", &f.max_open_mrs, &mut errors),
        expires_in_days: number("expires_in_days", &f.expires_in_days, &mut errors),
        required_checks: lines(&f.required_checks),
        reviewers: f
            .reviewers
            .split(',')
            .map(|r| r.trim().trim_start_matches('@').to_owned())
            .filter(|r| !r.is_empty())
            .collect(),
        content_trust: if f.read_all.is_some() {
            ContentTrust::All
        } else {
            ContentTrust::parse(&f.content_trust).unwrap_or_default()
        },
        plan: PlanMode::parse(&f.plan),
    };
    let result = if errors.is_empty() {
        state
            .services
            .create_work_order(&s.subject, (&ns, &repo), &order)
            .await
    } else {
        Err(ServiceError::Invalid(errors))
    };
    match result {
        Ok(v) => Ok(
            Redirect::to(&format!("/{ns}/{repo}/work-orders/{}", v.order.number)).into_response(),
        ),
        Err(ServiceError::Invalid(errors)) => {
            // The service names fields by JSON pointer; the form by id.
            let errors = errors
                .into_iter()
                .map(|e| FieldError {
                    field: e.field.trim_start_matches('/').to_owned(),
                    ..e
                })
                .collect();
            delegate_page(
                &state,
                ctx,
                &s.subject,
                (&ns, &repo, &kind, target),
                Some((f, errors)),
            )
            .await
        }
        Err(ServiceError::Conflict(slath_service::Conflict { detail: why, .. })) => {
            let errors = vec![FieldError::new("bot", "conflict", why)];
            delegate_page(
                &state,
                ctx,
                &s.subject,
                (&ns, &repo, &kind, target),
                Some((f, errors)),
            )
            .await
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/{ns}/{repo}/issues/{n}/delegate",
            Access::Resource,
            axum::routing::get(show_issue_delegate).post(issue_delegate),
        )
        .route_as(
            "/{ns}/{repo}/merge-requests/{n}/delegate",
            Access::Resource,
            axum::routing::get(show_mr_delegate).post(mr_delegate),
        )
        .route_as(
            "/{ns}/{repo}/work-orders/{n}",
            Access::Resource,
            axum::routing::get(page),
        )
        .route_as(
            "/{ns}/{repo}/work-orders/{n}/stop",
            Access::Resource,
            axum::routing::post(stop),
        )
        .route_as(
            "/{ns}/{repo}/work-orders/{n}/plans",
            Access::Resource,
            axum::routing::post(write_plan),
        )
        .route_as(
            "/{ns}/{repo}/work-orders/{n}/plans/{version}/approve",
            Access::Resource,
            axum::routing::post(approve_plan),
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn deliveries_say_where_from_and_what() {
        let d = serde_json::json!({"branch": "main", "commit": "3f2a1c9e0d",
            "files": [{"path": "AGENTS.md", "blob": "a"}, {"path": "CLAUDE.md", "blob": "b"}]});
        assert_eq!(
            super::delivered(&d).unwrap(),
            "Instructions delivered from main at 3f2a1c9: AGENTS.md, CLAUDE.md"
        );
        let none = serde_json::json!({"branch": "dev", "commit": "abc", "files": []});
        assert_eq!(
            super::delivered(&none).unwrap(),
            "No instruction files on dev at abc"
        );
        assert!(super::delivered(&serde_json::json!({})).is_none());
    }
}
