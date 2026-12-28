// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Work orders: a person with write access delegates an issue, or a
//! follow-up on a merge request, to a bot.
//!
//! The order names the bot, the goal, optional instructions and path
//! scope, a budget (revisions, open merge requests, expiry), required
//! checks, and reviewers. The bot claims it for a short-lived task token
//! that may push only branches under `wo/<n>/` and work on the order's
//! issue and merge requests. Each decision about something done under the
//! order is one of its events, kept as long as the repository.
//!
//! The bot must hold the write role on the repository itself: a task
//! token is the bot's own role narrowed to the order, never anyone else's.

use serde::Deserialize;
use slath_core::Secret;
use slath_core::authz::{self, Action, Credential, Role, Subject, UserKind, UserState};
use slath_core::content_trust::Filter;
use slath_core::credential::CredentialKind;
use slath_core::ids::UserId;
use slath_core::origin::{ContentTrust, Origin};
use slath_core::sensitive_paths::invalid_glob;
use slath_db::merge_requests::MergeRequest;
use slath_db::work_orders::{Event, NewWorkOrder, WorkOrder};
use time::OffsetDateTime;

use crate::Services;
use crate::audit::Target;
use crate::error::{FieldError, Result, ServiceError};
use crate::repos::RepoAccess;
use crate::{Conflict, ConflictCode};

/// The longest goal, in bytes.
pub const GOAL_MAX_BYTES: usize = 16 * 1024;
/// The longest instructions, in bytes.
pub const INSTRUCTIONS_MAX_BYTES: usize = 64 * 1024;
/// Most path globs in a scope.
pub const SCOPE_MAX: usize = 50;
/// Most required status contexts.
pub const CHECKS_MAX: usize = 20;
/// Most reviewers.
pub const REVIEWERS_MAX: usize = 10;
/// Most open merge requests one order may have.
pub const OPEN_MRS_MAX: i32 = 10;
/// Defaults: revisions, minutes of CI, open merge requests, days to run.
pub const DEFAULT_REVISIONS: i32 = 20;
pub const DEFAULT_CI_MINUTES: i32 = 500;
pub const DEFAULT_OPEN_MRS: i32 = 1;
pub const DEFAULT_DAYS: i64 = 7;

/// What an order is for: an issue or a merge request of its repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetRef {
    Issue(i32),
    MergeRequest(i32),
}

/// An order as requested; the bot is named, the budget optional.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewOrder {
    pub target: TargetRef,
    pub bot: String,
    pub goal: String,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default)]
    pub max_revisions: Option<i32>,
    #[serde(default)]
    pub max_open_mrs: Option<i32>,
    /// How long CI may work for it, over all jobs.
    #[serde(default)]
    pub max_ci_minutes: Option<i32>,
    /// Days until the order ends at the latest.
    #[serde(default)]
    pub expires_in_days: Option<i64>,
    #[serde(default)]
    pub required_checks: Vec<String>,
    /// Reviewers by name.
    #[serde(default)]
    pub reviewers: Vec<String>,
    /// Whose text and merge requests the task token reads.
    #[serde(default)]
    pub content_trust: ContentTrust,
    /// Whether the bot submits a plan first; the repository's default
    /// when left out.
    #[serde(default)]
    pub plan: Option<crate::plans::PlanMode>,
}

/// An order as its readers see it.
#[derive(Debug, Clone)]
pub struct OrderView {
    pub order: WorkOrder,
    pub namespace: String,
    pub repo: String,
    /// The target's number and title.
    pub target_number: i32,
    pub target_title: String,
    /// Who wrote the target's title.
    pub target_origin: Origin,
    pub bot: String,
    pub creator: Option<String>,
    pub reviewers: Vec<String>,
    pub ended_by: Option<String>,
    /// Where the order's plans stand.
    pub plans: crate::plans::PlanState,
    /// Commands that check out only the order's scope (its approved
    /// plan's paths, else its own), when one narrows the checkout.
    pub sparse_checkout: Option<slath_core::work_scope::SparseCheckout>,
    /// How long CI has worked for it, in minutes, rounded up.
    pub used_ci_minutes: i64,
}

impl OrderView {
    /// The branch prefix the order's task token may push under.
    #[must_use]
    pub fn branch_prefix(&self) -> String {
        branch_prefix(self.order.number)
    }
}

/// What a task token acts on, for [`Services::task_scope`].
#[derive(Debug, Clone, Copy)]
pub enum TaskItem<'a> {
    /// An issue, by ID.
    Issue(uuid::Uuid),
    Mr(&'a MergeRequest),
    /// Opening a merge request from `branch` (a short name) of a repository.
    NewMr {
        source_repo: slath_core::ids::RepoId,
        branch: &'a str,
    },
    /// Reporting a status on a commit.
    Commit(&'a str),
    /// The order itself (its plans), by ID.
    Order(uuid::Uuid),
}

tokio::task_local! {
    /// The rule that refused a task token's request, for its order event.
    pub static ORDER_POLICY: std::sync::Arc<std::sync::Mutex<Option<&'static str>>>;
}

/// Notes the rule that refused the current task token request.
fn note_policy(policy: &'static str) {
    let _ = ORDER_POLICY.try_with(|p| {
        if let Ok(mut p) = p.lock() {
            *p = Some(policy);
        }
    });
}

/// The outcome of [`Services::task_push`].
#[derive(Debug)]
pub(crate) enum TaskPush {
    /// Go on with this access (cleared for pushing, for a task token).
    Pass(Option<Box<RepoAccess>>),
    /// Refuse the whole push with this message.
    Denied(String),
}

/// A task token from a claim, shown once.
#[derive(Debug)]
pub struct Claim {
    pub token: Secret<String>,
    pub expires_at: OffsetDateTime,
}

/// The order number in a source ref `refs/heads/wo/<n>/…`.
#[must_use]
pub fn order_number(source_ref: &[u8]) -> Option<i32> {
    let rest = source_ref.strip_prefix(b"refs/heads/wo/")?;
    let end = rest.iter().position(|b| *b == b'/')?;
    std::str::from_utf8(&rest[..end])
        .ok()?
        .parse()
        .ok()
        .filter(|n: &i32| *n > 0)
}

/// `wo/<n>/`.
#[must_use]
pub fn branch_prefix(number: i32) -> String {
    format!("wo/{number}/")
}

fn human(subject: &Subject) -> Result<UserId> {
    match subject {
        Subject::User {
            id,
            kind: UserKind::Human,
            state: UserState::Active,
            ..
        } => Ok(*id),
        Subject::User { .. } => Err(ServiceError::Forbidden),
        _ => Err(ServiceError::Unauthenticated),
    }
}

/// Who, in words, stands behind a merge request content trust withholds.
#[must_use]
pub fn withheld_who(origin: Origin) -> &'static str {
    match origin {
        Origin::OutsideContributor => "an outside contributor",
        Origin::Member => "a member without write access",
        Origin::Bot => "a bot without a role here",
        Origin::Anonymous | Origin::Writer => "someone without a role here",
    }
}

/// Why a merge request can't be delegated under a limited content trust.
#[must_use]
pub fn withheld_reason(origin: Origin) -> String {
    format!(
        "This merge request has code or text from {}; the bot would read their code and \
         messages. Delegate it with content_trust: all to allow that.",
        withheld_who(origin)
    )
}

pub(crate) fn text_field(
    field: &str,
    text: Option<&str>,
    max: usize,
    errors: &mut Vec<FieldError>,
) -> Option<String> {
    let t = text.map(str::trim_end).filter(|t| !t.trim().is_empty())?;
    if t.len() > max {
        errors.push(FieldError::new(
            field,
            "too_long",
            format!("Keep it to {} KiB.", max / 1024),
        ));
    }
    Some(t.to_owned())
}

impl Services {
    /// The bot `name` if it may take orders in `a`'s repository: an active
    /// bot with the write role there (its effective role, capped by its
    /// owner's).
    async fn order_bot(&self, a: &RepoAccess, name: &str) -> Result<slath_db::users::User> {
        let refuse = || {
            ServiceError::invalid(
                "bot",
                "invalid",
                "Choose an active bot with write access to this repository.",
            )
        };
        let bot = slath_db::users::get_by_name(&self.pool, name.trim())
            .await?
            .filter(|u| u.kind == UserKind::Bot && u.state == UserState::Active)
            .ok_or_else(refuse)?;
        let subject = crate::notifications::user_subject(bot.id, &bot);
        let role = self.effective_role(&subject, &a.repo).await?;
        if role.is_some_and(|r| r >= Role::Write) {
            Ok(bot)
        } else {
            Err(refuse())
        }
    }

    /// The bots the subject could delegate to in `a`'s repository, by name.
    pub async fn order_bots(&self, a: &RepoAccess) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for name in slath_db::bots::names_with_access(&self.pool, a.repo.id).await? {
            if self.order_bot(a, &name).await.is_ok() {
                out.push(name);
            }
        }
        Ok(out)
    }

    /// [`Services::create_work_order`] from a JSON body, read only once
    /// the subject may delegate, so a refused caller learns nothing from
    /// how its body was judged.
    pub async fn create_work_order_json(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        body: &[u8],
    ) -> Result<OrderView> {
        human(subject)?;
        self.repo_access(subject, ns, repo, Action::WorkOrderCreate)
            .await?;
        let o: NewOrder = serde_json::from_slice(body).map_err(|e| {
            ServiceError::invalid(
                "body",
                "invalid",
                format!("This isn't a valid work order: {e}."),
            )
        })?;
        self.create_work_order(subject, (ns, repo), &o).await
    }

    /// Delegates an issue or a merge request to a bot. People with write
    /// access only; the target must be open and have no open order.
    pub async fn create_work_order(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        o: &NewOrder,
    ) -> Result<OrderView> {
        let creator = human(subject)?;
        let a = self
            .repo_access(subject, ns, repo, Action::WorkOrderCreate)
            .await?;
        // The target, readable and open.
        let (issue_id, mr_id) = match o.target {
            TargetRef::Issue(n) => {
                let i = slath_db::issues::get(&self.pool, a.repo.id, n)
                    .await?
                    .ok_or_else(|| {
                        ServiceError::invalid(
                            "/target",
                            "invalid",
                            "Choose an issue of this repository.",
                        )
                    })?;
                if i.state != "open" {
                    return Err(Conflict::new(
                        ConflictCode::NotOpen,
                        "This issue is closed, so it can't be delegated.",
                    )
                    .with("state", i.state.clone())
                    .into());
                }
                (Some(i.id), None)
            }
            TargetRef::MergeRequest(n) => {
                let m = slath_db::merge_requests::get(&self.pool, a.repo.id, n)
                    .await?
                    .ok_or_else(|| {
                        ServiceError::invalid(
                            "/target",
                            "invalid",
                            "Choose a merge request of this repository.",
                        )
                    })?;
                if m.state != "open" {
                    return Err(crate::conflicts::not_open_as(
                        &m,
                        "This merge request isn't open, so it can't be delegated.",
                    ));
                }
                (None, Some(*m.id.as_uuid()))
            }
        };
        let bot = self.order_bot(&a, &o.bot).await?;
        if let TargetRef::MergeRequest(n) = o.target
            && let Some(origin) = self.withheld_under(&a, n, o.content_trust).await?
        {
            return Err(ServiceError::invalid(
                "/content_trust",
                "withheld",
                withheld_reason(origin),
            ));
        }

        let mut errors = Vec::new();
        let goal = text_field("/goal", Some(&o.goal), GOAL_MAX_BYTES, &mut errors);
        if goal.is_none() {
            errors.push(FieldError::new(
                "/goal",
                "required",
                "Say what the bot should do.",
            ));
        }
        let instructions = text_field(
            "/instructions",
            o.instructions.as_deref(),
            INSTRUCTIONS_MAX_BYTES,
            &mut errors,
        );
        let scope: Vec<String> = o
            .scope
            .iter()
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty())
            .collect();
        if scope.len() > SCOPE_MAX {
            errors.push(FieldError::new(
                "/scope",
                "too_many",
                format!("Name at most {SCOPE_MAX} paths."),
            ));
        }
        for g in &scope {
            if let Some(why) = invalid_glob(g) {
                errors.push(FieldError::new(
                    "/scope",
                    "invalid",
                    format!("{g:?} {why}."),
                ));
            }
        }
        let limits = &self.config.limits;
        let max_revisions = o.max_revisions.unwrap_or(DEFAULT_REVISIONS);
        let rev_max = i32::try_from(limits.work_order_max_revisions).unwrap_or(i32::MAX);
        if !(1..=rev_max).contains(&max_revisions) {
            errors.push(FieldError::new(
                "/max_revisions",
                "invalid",
                format!("Allow between 1 and {rev_max} revisions."),
            ));
        }
        let max_open_mrs = o.max_open_mrs.unwrap_or(DEFAULT_OPEN_MRS);
        if !(1..=OPEN_MRS_MAX).contains(&max_open_mrs) {
            errors.push(FieldError::new(
                "/max_open_mrs",
                "invalid",
                format!("Allow between 1 and {OPEN_MRS_MAX} open merge requests."),
            ));
        }
        let max_ci_minutes = o.max_ci_minutes.unwrap_or(DEFAULT_CI_MINUTES);
        let ci_max = i32::try_from(limits.work_order_max_ci_minutes).unwrap_or(i32::MAX);
        if !(1..=ci_max).contains(&max_ci_minutes) {
            errors.push(FieldError::new(
                "/max_ci_minutes",
                "invalid",
                format!("Allow between 1 and {ci_max} minutes."),
            ));
        }
        let days = o.expires_in_days.unwrap_or(DEFAULT_DAYS);
        let max_days = i64::from(limits.work_order_max_days);
        if !(1..=max_days).contains(&days) {
            errors.push(FieldError::new(
                "/expires_in_days",
                "invalid",
                format!("Let it run between 1 and {max_days} days."),
            ));
        }
        let expires_at = OffsetDateTime::now_utc() + time::Duration::days(days.clamp(1, max_days));
        let checks: Vec<String> = o
            .required_checks
            .iter()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        if checks.len() > CHECKS_MAX
            || checks
                .iter()
                .any(|c| c.len() > 255 || c.chars().any(char::is_control))
        {
            errors.push(FieldError::new(
                "/required_checks",
                "invalid",
                format!("Name at most {CHECKS_MAX} status contexts of up to 255 bytes."),
            ));
        }
        let mut reviewer_ids = Vec::new();
        if o.reviewers.len() > REVIEWERS_MAX {
            errors.push(FieldError::new(
                "/reviewers",
                "too_many",
                format!("Name at most {REVIEWERS_MAX} reviewers."),
            ));
        }
        for name in o
            .reviewers
            .iter()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
        {
            let user = slath_db::users::get_by_name(&self.pool, name)
                .await?
                .filter(|u| u.kind == UserKind::Human && u.state == UserState::Active);
            let readable = match &user {
                Some(u) => {
                    let s = crate::notifications::user_subject(u.id, u);
                    self.effective_role(&s, &a.repo).await?.is_some()
                        || a.repo.visibility != slath_core::authz::Visibility::Private
                }
                None => false,
            };
            match user {
                Some(u) if readable => {
                    if !reviewer_ids.contains(u.id.as_uuid()) {
                        reviewer_ids.push(*u.id.as_uuid());
                    }
                }
                _ => errors.push(FieldError::new(
                    "/reviewers",
                    "invalid",
                    format!("{name:?} isn't a person who can read this repository."),
                )),
            }
        }
        if !errors.is_empty() {
            return Err(ServiceError::Invalid(errors));
        }
        let goal = goal.unwrap_or_default();
        let mut texts = vec![("/goal".to_owned(), goal.as_str())];
        if let Some(i) = &instructions {
            texts.push(("/instructions".to_owned(), i.as_str()));
        }
        self.refuse_secrets(texts)?;

        let plan = match o.plan {
            Some(p) => p.as_str().to_owned(),
            None => a.repo.work_order_plan.clone(),
        };
        let origin = self.origin_of(subject, &a.repo).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let order = slath_db::work_orders::insert(
            &mut tx,
            &NewWorkOrder {
                repo_id: a.repo.id,
                target_kind: match o.target {
                    TargetRef::Issue(_) => "issue",
                    TargetRef::MergeRequest(_) => "merge_request",
                },
                issue_id,
                mr_id,
                bot_id: bot.id,
                creator_id: creator,
                origin: origin.as_str(),
                goal: &goal,
                instructions: instructions.as_deref(),
                scope: &scope,
                max_revisions,
                max_open_mrs,
                max_ci_minutes,
                expires_at,
                required_checks: &checks,
                reviewer_ids: &reviewer_ids,
                content_trust: o.content_trust.as_str(),
                plan: &plan,
            },
        )
        .await;
        let order = match order {
            Err(slath_db::DbError::Conflict(_)) => {
                let open =
                    slath_db::work_orders::open_for_target(&self.pool, issue_id, mr_id).await?;
                let mut c = Conflict::new(
                    ConflictCode::Target,
                    "This already has an open work order. Stop it first to delegate again.",
                );
                if let Some(open) = open {
                    c = c.with("work_order", open.number);
                }
                return Err(c.into());
            }
            other => other?,
        };
        slath_db::work_orders::insert_event(
            &mut *tx,
            order.id,
            ("work_order.create", "allowed", None),
            None,
            Some(creator),
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit(
            subject,
            "work_order.create",
            Target::new("work_order", Some(order.id)).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": order.number, "bot": bot.name}),
        )
        .await;
        self.webhook_work_order(Some(creator), order.id, "created")
            .await;
        self.order_view(&a, order).await
    }

    /// What the subject may read under its work order's content trust:
    /// `None` unless it's a task token whose order withholds something.
    /// An order that can't be found withholds everything below writers.
    pub async fn content_trust_filter(&self, subject: &Subject) -> Result<Option<Filter>> {
        let Subject::User {
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return Ok(None);
        };
        let Some(order) = slath_db::work_orders::get_by_id(&self.pool, *order_id).await? else {
            return Ok(Some(Filter {
                level: ContentTrust::Writers,
                ..Filter::default()
            }));
        };
        let level = ContentTrust::parse(&order.content_trust).unwrap_or(ContentTrust::Writers);
        if level == ContentTrust::All {
            return Ok(None);
        }
        let repo = slath_db::repos::get(&self.pool, order.repo_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let bots = self.trust_bots(&repo).await?;
        let withheld_mrs = self.withheld_mrs(&repo, level, &bots).await?;
        Ok(Some(Filter {
            level,
            namespace: repo.namespace.clone(),
            repo: repo.name.clone(),
            bots,
            withheld_mrs,
        }))
    }

    /// Who stands lowest behind merge request `number` of `a`'s repository
    /// if `level` would withhold it, for the delegate form.
    pub async fn withheld_under(
        &self,
        a: &RepoAccess,
        number: i32,
        level: ContentTrust,
    ) -> Result<Option<Origin>> {
        if level == ContentTrust::All {
            return Ok(None);
        }
        let bots = self.trust_bots(&a.repo).await?;
        Ok(self
            .withheld_mrs(&a.repo, level, &bots)
            .await?
            .get(&number)
            .copied())
    }

    /// Whether the subject's content trust hides the branch `name` (a
    /// short name): a withheld merge request's `mr/<n>`.
    pub async fn content_trust_hides_branch(&self, subject: &Subject, name: &str) -> Result<bool> {
        Ok(self
            .content_trust_filter(subject)
            .await?
            .is_some_and(|f| f.hides_branch(name)))
    }

    /// Whether the subject's content trust hides commit `oid` of `repo`:
    /// while merge requests are withheld, a commit is shown only when a
    /// branch or tag other than a withheld `mr/<n>` contains it.
    pub async fn content_trust_hides_commit(
        &self,
        subject: &Subject,
        repo: slath_core::ids::RepoId,
        oid: &slath_git::object::ObjectId,
    ) -> Result<bool> {
        let Some(f) = self.content_trust_filter(subject).await? else {
            return Ok(false);
        };
        if f.withheld_mrs.is_empty() {
            return Ok(false);
        }
        let refs =
            slath_git::browse::refs_containing(&self.runner, &self.repo_path(repo), oid, 10_000)
                .await
                .map_err(ServiceError::internal)?;
        let shown = refs.iter().any(|r| match r.strip_prefix(b"refs/heads/") {
            Some(b) => !f.hides_branch(&String::from_utf8_lossy(b)),
            None => true,
        });
        Ok(!shown)
    }

    /// The bots with access to `repo`, by name, with how they stand by
    /// their role there.
    async fn trust_bots(
        &self,
        repo: &slath_db::repos::Repo,
    ) -> Result<std::collections::HashMap<String, Origin>> {
        let mut bots = std::collections::HashMap::new();
        for name in slath_db::bots::names_with_access(&self.pool, repo.id).await? {
            if let Some(u) = slath_db::users::get_by_name(&self.pool, &name).await? {
                let s = crate::notifications::user_subject(u.id, &u);
                let role = self.effective_role(&s, repo).await?;
                bots.insert(name, Origin::of_bot(role));
            }
        }
        Ok(bots)
    }

    /// The merge requests of `repo` withheld whole under `level`: those
    /// whose text, or any of whose revisions' pushers, stands below it,
    /// with the lowest standing found. Pushers stand by their role now;
    /// revisions without a recorded pusher don't count.
    async fn withheld_mrs(
        &self,
        repo: &slath_db::repos::Repo,
        level: ContentTrust,
        bots: &std::collections::HashMap<String, Origin>,
    ) -> Result<std::collections::BTreeMap<i32, Origin>> {
        let mut standing: std::collections::HashMap<UserId, Origin> =
            std::collections::HashMap::new();
        let mut out = std::collections::BTreeMap::new();
        for m in slath_db::merge_requests::content_sources(&self.pool, repo.id).await? {
            let mut lowest = if m.origin == Origin::Bot {
                m.author
                    .as_deref()
                    .and_then(|a| bots.get(a).copied())
                    .unwrap_or(Origin::Bot)
            } else {
                m.origin
            };
            for p in &m.pushers {
                let s = match standing.get(p) {
                    Some(s) => *s,
                    None => {
                        let s = self.pusher_standing(*p, repo).await?;
                        standing.insert(*p, s);
                        s
                    }
                };
                lowest = lowest.min(s);
            }
            if !level.admits(lowest) {
                out.insert(m.number, lowest);
            }
        }
        Ok(out)
    }

    /// How a pusher stands on `repo` now: a person like a text author, a
    /// bot by its role.
    pub(crate) async fn pusher_standing(
        &self,
        id: UserId,
        repo: &slath_db::repos::Repo,
    ) -> Result<Origin> {
        let Some(u) = slath_db::users::get(&self.pool, id).await? else {
            return Ok(Origin::Anonymous);
        };
        let s = crate::notifications::user_subject(u.id, &u);
        if u.kind == UserKind::Bot {
            Ok(Origin::of_bot(self.effective_role(&s, repo).await?))
        } else {
            self.origin_of(&s, repo).await
        }
    }

    /// The view of `order`, with names resolved.
    pub(crate) async fn order_view(&self, a: &RepoAccess, order: WorkOrder) -> Result<OrderView> {
        let name = |id: Option<UserId>| async move {
            Ok::<_, ServiceError>(match id {
                Some(id) => slath_db::users::get(&self.pool, id).await?.map(|u| u.name),
                None => None,
            })
        };
        let gone = || (0, String::new(), Origin::Anonymous);
        let (target_number, target_title, target_origin) = match (order.issue_id, order.mr_id) {
            (Some(i), _) => slath_db::issues::get_by_id(&self.pool, i)
                .await?
                .map_or_else(gone, |i| (i.number, i.title, i.origin)),
            (_, Some(m)) => slath_db::merge_requests::get_by_id(
                &self.pool,
                slath_core::ids::MergeRequestId::from_uuid(m),
            )
            .await?
            .map_or_else(gone, |m| (m.number, m.title, m.origin)),
            _ => gone(),
        };
        let mut reviewers = Vec::new();
        for id in &order.reviewer_ids {
            if let Some(n) = name(Some(UserId::from_uuid(*id))).await? {
                reviewers.push(n);
            }
        }
        let sparse_checkout = self
            .order_paths(&order)
            .await?
            .and_then(|(paths, _)| slath_core::work_scope::sparse_checkout(&paths));
        let ci_seconds = slath_db::work_orders::ci_seconds(&self.pool, order.id).await?;
        Ok(OrderView {
            sparse_checkout,
            used_ci_minutes: ci_seconds.saturating_add(59) / 60,
            namespace: a.repo.namespace.clone(),
            repo: a.repo.name.clone(),
            target_number,
            target_title,
            target_origin,
            bot: name(Some(order.bot_id)).await?.unwrap_or_default(),
            creator: name(order.creator_id).await?,
            ended_by: name(order.ended_by).await?,
            plans: self.plan_state(order.id).await?,
            reviewers,
            order,
        })
    }

    /// Whether the subject is `order`'s bot, with a credential that may
    /// claim (so it may read the order without reading the repository).
    fn is_claimer(subject: &Subject, a: &RepoAccess, order: &WorkOrder) -> bool {
        matches!(subject, Subject::User { id, .. } if *id == order.bot_id)
            && a.can(subject, Action::WorkOrderClaim)
    }

    /// The repository and order `number` for a reader: everyone who can
    /// read the repository, and the order's bot with its claim credential.
    pub async fn work_order(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<(RepoAccess, OrderView)> {
        let a = match self.resolve_repo(subject, ns, repo).await? {
            crate::repos::Resolved::Repo(a) => *a,
            crate::repos::Resolved::Moved { namespace, name } => {
                return Err(ServiceError::Moved { namespace, name });
            }
        };
        let order = slath_db::work_orders::get(&self.pool, a.repo.id, number).await?;
        let readable = a.can(subject, Action::RepoRead)
            || order
                .as_ref()
                .is_some_and(|o| Self::is_claimer(subject, &a, o));
        match order {
            Some(o) if readable => {
                let o = self.expire_if_due(o).await?;
                let view = self.order_view(&a, o).await?;
                Ok((a, view))
            }
            // A token without the read scope reaches nothing here.
            _ if !readable => Err(ServiceError::Forbidden),
            _ => Err(ServiceError::NotFound),
        }
    }

    /// A repository's orders, newest first (`state` `open` or `ended`).
    pub async fn work_orders(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        state: Option<&str>,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<OrderView>> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        if state.is_some_and(|s| !matches!(s, "open" | "ended")) {
            return Err(ServiceError::invalid(
                "state",
                "invalid",
                "Choose open or ended.",
            ));
        }
        let rows = slath_db::work_orders::list(
            &self.pool,
            a.repo.id,
            state,
            offset.max(0),
            limit.clamp(1, 201),
        )
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for o in rows {
            let o = self.expire_if_due(o).await?;
            out.push(self.order_view(&a, o).await?);
        }
        Ok(out)
    }

    /// The open orders assigned to the calling bot, in the repositories its
    /// token names (the pull API).
    pub async fn assigned_work_orders(&self, subject: &Subject) -> Result<Vec<OrderView>> {
        let (bot, repos) = match subject {
            Subject::User {
                id,
                kind: UserKind::Bot,
                state: UserState::Active,
                credential: Credential::Token { repo_ids, .. },
                ..
            } => (*id, repo_ids.clone()),
            Subject::User { .. } => return Err(ServiceError::Forbidden),
            _ => return Err(ServiceError::Unauthenticated),
        };
        let ids: Option<Vec<uuid::Uuid>> =
            repos.map(|r| r.iter().map(|id| *id.as_uuid()).collect());
        let mut out = Vec::new();
        for o in slath_db::work_orders::open_for_bot(&self.pool, bot, ids.as_deref()).await? {
            let a = self
                .repo_access_by_id(subject, o.repo_id, Action::WorkOrderClaim)
                .await;
            let Ok(a) = a else { continue };
            let o = self.expire_if_due(o).await?;
            if o.state == "open" {
                out.push(self.order_view(&a, o).await?);
            }
        }
        Ok(out)
    }

    /// Ends `o` as expired if its time has passed.
    pub(crate) async fn expire_if_due(&self, o: WorkOrder) -> Result<WorkOrder> {
        if o.state == "open" && o.expires_at <= OffsetDateTime::now_utc() {
            self.end_work_order(&o, "expired", None).await?;
            return Ok(slath_db::work_orders::get_by_id(&self.pool, o.id)
                .await?
                .unwrap_or(o));
        }
        Ok(o)
    }

    /// Ends an open order with `reason`, recording the event; nothing if it
    /// has ended already. Returns whether this call ended it.
    pub(crate) async fn end_work_order(
        &self,
        o: &WorkOrder,
        reason: &str,
        by: Option<UserId>,
    ) -> Result<bool> {
        self.end_work_order_for(o, reason, None, by).await
    }

    /// [`Self::end_work_order`], with the `cause` of a stop (`bot` or
    /// `creator`) that no person decided.
    async fn end_work_order_for(
        &self,
        o: &WorkOrder,
        reason: &str,
        cause: Option<&str>,
        by: Option<UserId>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let ended = slath_db::work_orders::end(&mut *tx, o.id, (reason, cause), by).await?;
        if ended {
            slath_db::work_orders::insert_event(
                &mut *tx,
                o.id,
                ("work_order.end", "allowed", Some(reason)),
                None,
                by,
            )
            .await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if ended {
            self.webhook_work_order(by, o.id, "ended").await;
        }
        Ok(ended)
    }

    /// Stops an open order: its creator, the bot's managers, and anyone
    /// with the write role. Audited.
    pub async fn stop_work_order(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<OrderView> {
        let me = human(subject)?;
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !self.may_stop_work_order(subject, &a, &view).await {
            return Err(ServiceError::Forbidden);
        }
        if view.order.state != "open" {
            return Err(ended(&view.order, "This work order has ended already."));
        }
        self.end_work_order(&view.order, "stopped", Some(me))
            .await?;
        self.audit(
            subject,
            "work_order.stop",
            Target::new("work_order", Some(view.order.id)).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": number}),
        )
        .await;
        let o = slath_db::work_orders::get_by_id(&self.pool, view.order.id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        self.order_view(&a, o).await
    }

    /// Exchanges the calling bot's claim credential for a task token of
    /// its order `number`, shown once. Claiming again renews: it revokes
    /// the order's earlier task tokens. Another bot gets "not found", an
    /// ended order a conflict.
    pub async fn claim_work_order(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<Claim> {
        let (bot, job) = match subject {
            Subject::User {
                id,
                kind: UserKind::Bot,
                state: UserState::Active,
                credential: Credential::Token { job, .. },
                ..
            } => (*id, *job),
            Subject::User { .. } => return Err(ServiceError::Forbidden),
            _ => return Err(ServiceError::Unauthenticated),
        };
        let (a, view) = match self.work_order(subject, (ns, repo), number).await {
            Ok(x) => x,
            Err(ServiceError::Forbidden) => return Err(ServiceError::NotFound),
            Err(e) => return Err(e),
        };
        if view.order.bot_id != bot {
            return Err(ServiceError::NotFound);
        }
        if !a.can(subject, Action::WorkOrderClaim) {
            return Err(ServiceError::Forbidden);
        }
        // An order cut off from its bot or its delegator ends here, before
        // a token is made that would fail on its first use.
        if view.order.state != "open" || !self.order_goes_on(&view.order).await? {
            return Err(ended(
                &view.order,
                "This work order has ended, so it can't be claimed.",
            ));
        }
        let token = slath_auth::token::new_credential(CredentialKind::TaskToken)
            .map_err(ServiceError::internal)?;
        let minutes = i64::from(self.config.limits.task_token_minutes);
        let expires_at = (OffsetDateTime::now_utc() + time::Duration::minutes(minutes))
            .min(view.order.expires_at);
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let run = match job {
            Some(job) => {
                let run = slath_db::bot_workflows::take(&mut tx, job, view.order.id, bot).await?;
                let why = "This CI job works on another work order. One job claims only one.";
                let run = run.ok_or_else(|| ServiceError::conflict(why.to_owned()))?;
                Some(format!("/runs/{run}"))
            }
            None => None,
        };
        slath_db::work_orders::claim(
            &mut tx,
            view.order.id,
            (
                &slath_auth::token::pat_display_prefix(token.expose()),
                &slath_auth::token::storage_hash(token.expose()),
            ),
            expires_at,
            job,
        )
        .await?;
        slath_db::work_orders::insert_event(
            &mut *tx,
            view.order.id,
            ("work_order.claim", "allowed", None),
            run.as_deref(),
            Some(bot),
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit(
            subject,
            "work_order.claim",
            Target::new("work_order", Some(view.order.id)).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": number}),
        )
        .await;
        self.webhook_work_order(Some(bot), view.order.id, "claimed")
            .await;
        Ok(Claim { token, expires_at })
    }

    /// For a task token, the writes its order allows on `item`, set on
    /// `a`; every other subject gets `a` back as it is. An item outside
    /// the order leaves `a` without them, so the caller's check refuses,
    /// and notes the deciding rule for the request's order event.
    pub(crate) async fn task_clear(
        &self,
        subject: &Subject,
        mut a: RepoAccess,
        item: TaskItem<'_>,
    ) -> Result<RepoAccess> {
        let Subject::User {
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return Ok(a);
        };
        let order = slath_db::work_orders::get_by_id(&self.pool, *order_id)
            .await?
            .filter(|o| o.state == "open")
            .ok_or(ServiceError::Unauthenticated)?;
        let prefix = format!("refs/heads/{}", branch_prefix(order.number));
        let own_mr = |m: &MergeRequest| {
            m.repo_id == order.repo_id
                && m.source_repo_id == Some(order.repo_id)
                && m.source_ref.starts_with(prefix.as_bytes())
        };
        let cleared: Result<&'static [Action], &'static str> = match item {
            TaskItem::Issue(id) if order.issue_id == Some(id) => Ok(authz::TASK_ON_TARGET),
            TaskItem::Issue(_) => Err("order.target"),
            TaskItem::Mr(m) if own_mr(m) => Ok(authz::TASK_ON_OWN_MR),
            TaskItem::Mr(m) if order.mr_id == Some(*m.id.as_uuid()) => Ok(authz::TASK_ON_TARGET),
            TaskItem::Mr(_) => Err("order.target"),
            TaskItem::NewMr {
                source_repo,
                branch,
            } => {
                if source_repo != order.repo_id
                    || !format!("refs/heads/{branch}").starts_with(&prefix)
                {
                    Err("order.prefix")
                } else {
                    let (open, _) = slath_db::work_orders::order_mr_usage(
                        &self.pool,
                        order.repo_id,
                        prefix.as_bytes(),
                    )
                    .await?;
                    if open >= i64::from(order.max_open_mrs) {
                        note_policy("order.budget.open_mrs");
                        return Err(Conflict::new(
                            ConflictCode::Budget,
                            format!(
                                "Work order {} may have at most {} open merge request{}. Close one first.",
                                order.number,
                                order.max_open_mrs,
                                if order.max_open_mrs == 1 { "" } else { "s" }
                            ),
                        )
                        .with("budget", "open_mrs")
                        .with("used", open)
                        .with("limit", order.max_open_mrs)
                        .into());
                    }
                    Ok(authz::TASK_NEW_MR)
                }
            }
            TaskItem::Order(id) if id == order.id => Ok(authz::TASK_ON_ORDER),
            TaskItem::Order(_) => Err("order.target"),
            TaskItem::Commit(oid) => {
                if slath_db::work_orders::is_order_head(
                    &self.pool,
                    order.repo_id,
                    prefix.as_bytes(),
                    oid,
                )
                .await?
                {
                    Ok(authz::TASK_STATUS)
                } else {
                    Err("order.target")
                }
            }
        };
        match cleared {
            Ok(actions) => a.ctx.task_actions = actions,
            Err(policy) => {
                note_policy(policy);
                a.ctx.task_actions = &[];
            }
        }
        Ok(a)
    }

    /// Records what a task token's request did: `action` (such as
    /// `POST /issues/{number}/comments`), allowed or denied, the rule that
    /// denied it, and the target (the request's path).
    pub async fn record_task_request(
        &self,
        subject: &Subject,
        action: &str,
        allowed: bool,
        policy: Option<&str>,
        target: &str,
    ) {
        let Subject::User {
            id,
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return;
        };
        let action: String = action.chars().take(64).collect();
        let target: String = target.chars().take(1024).collect();
        if let Err(e) = slath_db::work_orders::insert_event(
            &self.pool,
            *order_id,
            (&action, if allowed { "allowed" } else { "denied" }, policy),
            Some(&target),
            Some(*id),
        )
        .await
        {
            tracing::error!(error = %e, "recording a work order event failed");
        }
    }

    /// The pre-receive check of a task token's push: every ref is a branch
    /// under the order's prefix, and the revisions it would add stay
    /// within the budget. Records the decision as an order event. Other
    /// subjects pass through unchanged.
    pub(crate) async fn task_push(
        &self,
        subject: &Subject,
        access: Option<RepoAccess>,
        updates: &[slath_git::ipc::RefUpdate],
    ) -> Result<TaskPush> {
        let Subject::User {
            id: bot,
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return Ok(TaskPush::Pass(access.map(Box::new)));
        };
        let Some(order) = slath_db::work_orders::get_by_id(&self.pool, *order_id)
            .await?
            .filter(|o| o.state == "open")
        else {
            return Ok(TaskPush::Denied(
                "slath: push rejected: this work order has ended".to_owned(),
            ));
        };
        let n = order.number;
        let prefix = format!("refs/heads/{}", branch_prefix(n));
        let names: Vec<String> = updates
            .iter()
            .map(|u| String::from_utf8_lossy(&u.name).into_owned())
            .collect();
        let target = names.join(" ");
        let event = |decision: &'static str, policy: Option<&'static str>| {
            slath_db::work_orders::insert_event(
                &self.pool,
                order.id,
                ("git.push", decision, policy),
                Some(&target),
                Some(*bot),
            )
        };
        if let Some(bad) = names.iter().find(|r| !r.starts_with(&prefix)) {
            event("denied", Some("order.prefix")).await?;
            return Ok(TaskPush::Denied(format!(
                "slath: push rejected: work order {n} may push only to wo/{n}/… (not {bad})"
            )));
        }
        if order.plan == crate::plans::PlanMode::Required.as_str()
            && self.approved_plan(&order).await?.is_none()
        {
            event("denied", Some("order.plan")).await?;
            return Ok(TaskPush::Denied(format!(
                "slath: push rejected: work order {n} needs an approved plan before it pushes; \
                 submit one (POST …/work-orders/{n}/plans) and ask a person with write access \
                 to approve it"
            )));
        }
        let (_, used) =
            slath_db::work_orders::order_mr_usage(&self.pool, order.repo_id, prefix.as_bytes())
                .await?;
        let sources =
            slath_db::work_orders::open_order_sources(&self.pool, order.repo_id, prefix.as_bytes())
                .await?;
        let adds = updates
            .iter()
            .filter(|u| !u.new.bytes().all(|b| b == b'0') && sources.contains(&u.name))
            .count();
        let adds = i64::try_from(adds).unwrap_or(i64::MAX);
        if used.saturating_add(adds) > i64::from(order.max_revisions) {
            event("denied", Some("order.budget.revisions")).await?;
            return Ok(TaskPush::Denied(format!(
                "slath: push rejected: work order {n} has used its {} revisions",
                order.max_revisions
            )));
        }
        event("allowed", None).await?;
        Ok(TaskPush::Pass(access.map(|mut a| {
            a.ctx.task_actions = authz::TASK_PUSH;
            Box::new(a)
        })))
    }

    /// After `m` merged or closed: an order it was the target of ends
    /// `closed`; an order it belongs to (from a branch under the order's
    /// prefix) ends `merged` once it merged and no other of its merge
    /// requests is open. Failures are logged; the merge or close stands.
    pub(crate) async fn work_orders_after_mr(&self, m: &MergeRequest, merged: bool) {
        if let Err(e) = self.end_orders_after_mr(m, merged).await {
            tracing::error!(error = %e, "ending work orders after a merge request failed");
        }
    }

    async fn end_orders_after_mr(&self, m: &MergeRequest, merged: bool) -> Result<()> {
        if let Some(o) =
            slath_db::work_orders::open_for_target(&self.pool, None, Some(*m.id.as_uuid())).await?
        {
            self.end_work_order(&o, "closed", None).await?;
        }
        if !merged || m.source_repo_id != Some(m.repo_id) {
            return Ok(());
        }
        let Some(number) = order_number(&m.source_ref) else {
            return Ok(());
        };
        let Some(o) = slath_db::work_orders::get(&self.pool, m.repo_id, number)
            .await?
            .filter(|o| o.state == "open")
        else {
            return Ok(());
        };
        let prefix = format!("refs/heads/{}", branch_prefix(number));
        let (open, _) =
            slath_db::work_orders::order_mr_usage(&self.pool, m.repo_id, prefix.as_bytes()).await?;
        if open == 0 {
            self.end_work_order(&o, "merged", None).await?;
        }
        Ok(())
    }

    /// After issue `id` closed, its open order ends `closed`.
    pub(crate) async fn work_orders_after_issue_closed(&self, id: uuid::Uuid) {
        let r = async {
            if let Some(o) =
                slath_db::work_orders::open_for_target(&self.pool, Some(id), None).await?
            {
                self.end_work_order(&o, "closed", None).await?;
            }
            Ok::<_, ServiceError>(())
        }
        .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "ending a work order after its issue closed failed");
        }
    }

    /// Ends every open order of `bot` as `stopped` (the bot was stopped or
    /// suspended), by `by`.
    pub(crate) async fn stop_bot_work_orders(
        &self,
        bot: UserId,
        by: Option<UserId>,
    ) -> Result<usize> {
        let mut n = 0;
        for o in slath_db::work_orders::open_for_bot(&self.pool, bot, None).await? {
            if self
                .end_work_order_for(&o, "stopped", Some("bot"), by)
                .await?
            {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Why `o` can't go on, if it can't: its bot is no longer active or
    /// lost the write role (`bot`), or the person who delegated it was
    /// deleted or lost write access (`creator`). Computed from the current
    /// grants, so however the access went, the order stops.
    pub(crate) async fn order_cut_off(&self, o: &WorkOrder) -> Result<Option<&'static str>> {
        let Some(repo) = slath_db::repos::get(&self.pool, o.repo_id).await? else {
            return Ok(Some("bot"));
        };
        let writes = |u: Option<slath_db::users::User>, kind: UserKind| {
            let repo = &repo;
            async move {
                let Some(u) = u.filter(|u| u.state == UserState::Active && u.kind == kind) else {
                    return Ok::<_, ServiceError>(false);
                };
                let s = crate::notifications::user_subject(u.id, &u);
                Ok(self
                    .effective_role(&s, repo)
                    .await?
                    .is_some_and(|r| r >= Role::Write))
            }
        };
        let bot = slath_db::users::get(&self.pool, o.bot_id).await?;
        if !writes(bot, UserKind::Bot).await? {
            return Ok(Some("bot"));
        }
        let creator = match o.creator_id {
            Some(c) => slath_db::users::get(&self.pool, c).await?,
            None => None,
        };
        if !writes(creator, UserKind::Human).await? {
            return Ok(Some("creator"));
        }
        Ok(None)
    }

    /// Ends `o` as `stopped` when it [can't go on](Self::order_cut_off).
    /// Whether it was open and can go on.
    pub(crate) async fn order_goes_on(&self, o: &WorkOrder) -> Result<bool> {
        match self.order_cut_off(o).await? {
            Some(cause) => {
                self.end_work_order_for(o, "stopped", Some(cause), None)
                    .await?;
                Ok(false)
            }
            None => Ok(o.state == "open"),
        }
    }

    /// Ends open orders that can't go on: past their time (`expired`), or
    /// [cut off](Self::order_cut_off) from their bot or the person who
    /// delegated them (`stopped`). Their task tokens fail already; this
    /// makes the orders say so.
    pub async fn sweep_work_orders(&self) -> Result<usize> {
        let mut n = 0;
        for o in slath_db::work_orders::due(&self.pool).await? {
            if self.end_work_order(&o, "expired", None).await? {
                n += 1;
            }
        }
        for o in slath_db::work_orders::open_all(&self.pool).await? {
            if let Some(cause) = self.order_cut_off(&o).await?
                && self
                    .end_work_order_for(&o, "stopped", Some(cause), None)
                    .await?
            {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The work order `m` belongs to (its source is a branch under the
    /// order's prefix in the same repository), if any, open or ended.
    pub(crate) async fn order_of_mr(&self, m: &MergeRequest) -> Result<Option<WorkOrder>> {
        if m.source_repo_id != Some(m.repo_id) {
            return Ok(None);
        }
        match order_number(&m.source_ref) {
            Some(n) => Ok(slath_db::work_orders::get(&self.pool, m.repo_id, n).await?),
            None => Ok(None),
        }
    }

    /// The status contexts `m`'s work order adds to its required checks:
    /// the order's own, and those its approved plan's criteria name.
    pub(crate) async fn order_required_checks(&self, m: &MergeRequest) -> Result<Vec<String>> {
        let Some(o) = self.order_of_mr(m).await? else {
            return Ok(Vec::new());
        };
        let mut checks = o.required_checks.clone();
        if let Some(plan) = self.approved_plan(&o).await? {
            for c in crate::plans::criteria_of(&plan) {
                if let Some(ctx) = c.context
                    && !checks.contains(&ctx)
                {
                    checks.push(ctx);
                }
            }
        }
        Ok(checks)
    }

    /// The path scope of `m`'s work order and where it comes from: the
    /// approved plan's paths when it names some (`plan`), else the order's
    /// own scope (`order`); `None` without an order or a scope.
    pub(crate) async fn order_scope(
        &self,
        m: &MergeRequest,
    ) -> Result<Option<(Vec<String>, &'static str)>> {
        let Some(o) = self.order_of_mr(m).await? else {
            return Ok(None);
        };
        self.order_paths(&o).await
    }

    /// [`Self::order_scope`] for an order already read.
    pub(crate) async fn order_paths(
        &self,
        o: &slath_db::work_orders::WorkOrder,
    ) -> Result<Option<(Vec<String>, &'static str)>> {
        if let Some(plan) = self.approved_plan(o).await?
            && !plan.paths.is_empty()
        {
            return Ok(Some((plan.paths, "plan")));
        }
        Ok((!o.scope.is_empty()).then_some((o.scope.clone(), "order")))
    }

    /// Requests the reviewers of `m`'s work order on it, in the name of the
    /// order's creator. Failures are logged; the merge request stands.
    pub(crate) async fn request_order_reviewers(&self, m: &MergeRequest) {
        let r = async {
            let Some(o) = self.order_of_mr(m).await? else {
                return Ok::<_, ServiceError>(());
            };
            let Some(creator) = o.creator_id else {
                return Ok(());
            };
            let mut asked = Vec::new();
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            for id in o.reviewer_ids.iter().map(|u| UserId::from_uuid(*u)) {
                if m.author_id == Some(id) {
                    continue;
                }
                slath_db::merge_requests::add_reviewer(&mut *tx, m.id, id, creator).await?;
                let name = slath_db::users::get(&self.pool, id)
                    .await?
                    .map(|u| u.name)
                    .unwrap_or_default();
                slath_db::issues::insert_event(
                    &mut *tx,
                    m.repo_id,
                    "merge_request",
                    *m.id.as_uuid(),
                    Some(creator),
                    "review_requested",
                    &serde_json::json!({"user": name}),
                )
                .await?;
                asked.push(id);
            }
            tx.commit().await.map_err(ServiceError::internal)?;
            if !asked.is_empty() {
                self.notify_mr(
                    Some(creator),
                    m,
                    crate::notifications::MrActivity::ReviewRequested(asked),
                )
                .await;
            }
            Ok(())
        }
        .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "requesting a work order's reviewers failed");
        }
    }

    /// Webhook deliveries for `order`: `created`, `claimed`, or `ended`.
    /// The object has what the order's endpoint returns, with its text
    /// marked as untrusted. Failures are logged by the emitter.
    pub(crate) async fn webhook_work_order(
        &self,
        actor: Option<UserId>,
        order_id: uuid::Uuid,
        action: &str,
    ) {
        let Ok(Some(o)) = slath_db::work_orders::get_by_id(&self.pool, order_id).await else {
            return;
        };
        let Ok(Some(repo)) = slath_db::repos::get(&self.pool, o.repo_id).await else {
            return;
        };
        let name = |id: Option<UserId>| async move {
            match id {
                Some(id) => slath_db::users::get(&self.pool, id)
                    .await
                    .ok()
                    .flatten()
                    .map(|u| u.name),
                None => None,
            }
        };
        let (ns, rn) = (&repo.namespace, &repo.name);
        let base = self.web_base();
        let target = match (o.issue_id, o.mr_id) {
            (Some(i), _) => slath_db::issues::get_by_id(&self.pool, i)
                .await
                .ok()
                .flatten()
                .map(|i| serde_json::json!({"issue": i.number})),
            (_, Some(m)) => slath_db::merge_requests::get_by_id(
                &self.pool,
                slath_core::ids::MergeRequestId::from_uuid(m),
            )
            .await
            .ok()
            .flatten()
            .map(|m| serde_json::json!({"merge_request": m.number})),
            _ => None,
        };
        let object = serde_json::json!({
            "number": o.number,
            "target": target,
            "bot": name(Some(o.bot_id)).await,
            "creator": name(o.creator_id).await,
            "branch_prefix": branch_prefix(o.number),
            "goal": crate::webhooks::text(&o.goal),
            "instructions": o.instructions.as_deref().map(crate::webhooks::text),
            "scope": o.scope,
            "max_revisions": o.max_revisions,
            "max_open_mrs": o.max_open_mrs,
            "max_ci_minutes": o.max_ci_minutes,
            "expires_at": o.expires_at.format(&time::format_description::well_known::Rfc3339).ok(),
            "required_checks": o.required_checks,
            "content_trust": o.content_trust,
            "plan": o.plan,
            "approved_plan": self.plan_state(o.id).await.ok().and_then(|p| p.approved),
            "state": o.state,
            "end_reason": o.end_reason,
            "end_cause": o.end_cause,
            "untrusted_content": true,
            "origin": o.origin,
            "html_url": format!("{base}/{ns}/{rn}/work-orders/{}", o.number),
            "api_url": format!("{base}/api/v1/repos/{ns}/{rn}/work-orders/{}", o.number),
        });
        self.emit_webhook(
            o.repo_id,
            actor,
            ("work_order", Some(action)),
            crate::webhooks::Needs::Repo,
            serde_json::json!({"work_order": object}),
        )
        .await;
    }

    /// The numbers of order `number`'s merge requests, oldest first, for
    /// whoever may read the repository.
    pub async fn work_order_mrs(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<Vec<i32>> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::Forbidden);
        }
        let prefix = format!("refs/heads/{}", branch_prefix(view.order.number));
        Ok(
            slath_db::work_orders::order_mr_numbers(&self.pool, a.repo.id, prefix.as_bytes())
                .await?,
        )
    }

    /// Order `number` with what its page shows: its merge requests (oldest
    /// first) and how many revisions they have in all, for whoever may
    /// read the repository.
    pub async fn work_order_page(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<(RepoAccess, OrderView, Vec<MergeRequest>, i64)> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::NotFound);
        }
        let prefix = format!("refs/heads/{}", branch_prefix(view.order.number));
        let (_, revisions) =
            slath_db::work_orders::order_mr_usage(&self.pool, a.repo.id, prefix.as_bytes()).await?;
        let mut mrs = Vec::new();
        for n in slath_db::work_orders::order_mr_numbers(&self.pool, a.repo.id, prefix.as_bytes())
            .await?
        {
            if let Some(m) = slath_db::merge_requests::get(&self.pool, a.repo.id, n).await? {
                mrs.push(m);
            }
        }
        Ok((a, view, mrs, revisions))
    }

    /// Whether the subject may delegate in `a`'s repository now: a person
    /// with write access, with at least one bot that could take the order.
    pub async fn may_delegate(&self, subject: &Subject, a: &RepoAccess) -> Result<bool> {
        if human(subject).is_err() || !a.can(subject, Action::WorkOrderCreate) {
            return Ok(false);
        }
        Ok(!self.order_bots(a).await?.is_empty())
    }

    /// Whether the subject may stop `view`: its creator, anyone with the
    /// write role, and the bot's managers (people only).
    pub async fn may_stop_work_order(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        view: &OrderView,
    ) -> bool {
        let Ok(me) = human(subject) else {
            return false;
        };
        a.can(subject, Action::WorkOrderStop)
            || (view.order.creator_id == Some(me) && a.can(subject, Action::RepoRead))
            || self
                .managed_bot(subject, &view.bot, slath_core::authz::Scope::RepoWrite)
                .await
                .is_ok()
    }

    /// The open order of an issue or merge request, for showing it there.
    pub async fn latest_work_order(
        &self,
        a: &RepoAccess,
        issue: Option<uuid::Uuid>,
        mr: Option<uuid::Uuid>,
    ) -> Result<Option<OrderView>> {
        match slath_db::work_orders::latest_for_target(&self.pool, issue, mr).await? {
            Some(o) => {
                let o = self.expire_if_due(o).await?;
                Ok(Some(self.order_view(a, o).await?))
            }
            None => Ok(None),
        }
    }

    /// An order's events, oldest first, for its readers.
    pub async fn work_order_events(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<(Event, Option<String>)>> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::Forbidden);
        }
        let events = slath_db::work_orders::events(
            &self.pool,
            view.order.id,
            offset.max(0),
            limit.clamp(1, 201),
        )
        .await?;
        let mut out = Vec::with_capacity(events.len());
        for e in events {
            let actor = match e.actor_id {
                Some(id) => slath_db::users::get(&self.pool, id).await?.map(|u| u.name),
                None => None,
            };
            out.push((e, actor));
        }
        Ok(out)
    }
}

/// The order has ended: `ended`, with how it ended (`merged`, `closed`,
/// `expired`, or `stopped`) as its `state`.
pub(crate) fn ended(order: &WorkOrder, detail: &str) -> ServiceError {
    Conflict::new(ConflictCode::Ended, detail)
        .with("state", order.end_reason.clone())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_name_their_target_and_refuse_unknown_fields() {
        let o: NewOrder =
            serde_json::from_str(r#"{"target":{"issue":3},"bot":"b","goal":"Fix it"}"#).unwrap();
        assert_eq!(o.target, TargetRef::Issue(3));
        let m: NewOrder = serde_json::from_str(
            r#"{"target":{"merge_request":4},"bot":"b","goal":"x","scope":["src/**"]}"#,
        )
        .unwrap();
        assert_eq!(m.target, TargetRef::MergeRequest(4));
        assert!(
            serde_json::from_str::<NewOrder>(
                r#"{"target":{"issue":3},"bot":"b","goal":"x","budget":1}"#
            )
            .is_err()
        );
        assert_eq!(branch_prefix(17), "wo/17/");
        assert_eq!(order_number(b"refs/heads/wo/17/fix"), Some(17));
        assert_eq!(order_number(b"refs/heads/wo/17"), None);
        assert_eq!(order_number(b"refs/heads/wo/x/fix"), None);
        assert_eq!(order_number(b"refs/heads/topic"), None);
    }
}
