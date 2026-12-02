// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Plans before code: a work order's bot (or a person with write access)
//! says how the work will be done, and a person approves a version.
//!
//! A plan is its author's claim; the approval is a person's decision.
//! With the order's setting `required`, its task token can't push before
//! a version is approved. The approved plan's paths narrow the order's
//! scope for the facts, and its criteria that name a status context join
//! the required checks of the order's merge requests. Nothing is copied:
//! the effects are read from the newest approved version when needed.

use serde::{Deserialize, Serialize};
use slath_core::authz::{Action, Credential, Subject, UserKind, UserState};
use slath_core::ids::UserId;
use slath_core::sensitive_paths::{glob_within, invalid_glob};
use slath_db::work_orders::{NewPlan, Plan, WorkOrder};

use crate::Services;
use crate::audit::Target;
use crate::error::{FieldError, Result, ServiceError};
use crate::work_orders::{TaskItem, text_field};
use crate::{Conflict, ConflictCode};

/// The longest approach and questions, in bytes.
pub const TEXT_MAX_BYTES: usize = 16 * 1024;
/// The longest criterion, in bytes.
pub const CRITERION_MAX_BYTES: usize = 1024;
/// Most path and test globs.
pub const GLOBS_MAX: usize = 50;
/// Most acceptance criteria.
pub const CRITERIA_MAX: usize = 20;

/// Whether an order asks for a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    /// No plan: the bot starts at once.
    #[default]
    None,
    /// A plan is welcome; nothing waits for it.
    Optional,
    /// Pushes wait for an approved plan.
    Required,
}

impl PlanMode {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "optional" => Some(Self::Optional),
            "required" => Some(Self::Required),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Optional => "optional",
            Self::Required => "required",
        }
    }
}

/// An acceptance criterion: what must hold, and optionally the status
/// context that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// A plan version as submitted.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPlanInput {
    pub approach: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub tests: Vec<String>,
    #[serde(default)]
    pub criteria: Vec<Criterion>,
    #[serde(default)]
    pub questions: Option<String>,
}

/// A plan version as its readers see it.
#[derive(Debug, Clone)]
pub struct PlanView {
    pub plan: Plan,
    pub author: Option<String>,
    pub approver: Option<String>,
    pub criteria: Vec<Criterion>,
}

/// Where an order's plans stand, for the pages that mention the order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanState {
    /// The newest version, if there is one.
    pub newest: Option<i32>,
    /// The newest approved version, if there is one.
    pub approved: Option<i32>,
}

impl PlanState {
    /// The newest version, when it waits for an approval.
    #[must_use]
    pub fn waiting(&self) -> Option<i32> {
        self.newest.filter(|n| Some(*n) != self.approved)
    }
}

pub(crate) fn criteria_of(p: &Plan) -> Vec<Criterion> {
    serde_json::from_value(p.criteria.clone()).unwrap_or_default()
}

/// The trimmed, non-empty globs of `list`, with what's wrong with them.
fn globs(field: &str, list: &[String], errors: &mut Vec<FieldError>) -> Vec<String> {
    let out: Vec<String> = list
        .iter()
        .map(|g| g.trim().to_owned())
        .filter(|g| !g.is_empty())
        .collect();
    if out.len() > GLOBS_MAX {
        errors.push(FieldError::new(
            field,
            "too_many",
            format!("Name at most {GLOBS_MAX} paths."),
        ));
    }
    for (i, g) in out.iter().enumerate() {
        if let Some(why) = invalid_glob(g) {
            errors.push(FieldError::new(
                &format!("{field}/{i}"),
                "invalid",
                format!("{g:?} {why}."),
            ));
        }
    }
    out
}

impl Services {
    /// The newest approved plan of `order`, if any.
    pub(crate) async fn approved_plan(&self, order: &WorkOrder) -> Result<Option<Plan>> {
        Ok(slath_db::work_orders::approved_plan(&self.pool, order.id).await?)
    }

    /// The approved plan of the work order merge request `m` belongs to,
    /// with the order's number, for the merge request's readers.
    pub async fn mr_approved_plan(
        &self,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Option<(i32, PlanView)>> {
        let Some(o) = self.order_of_mr(m).await? else {
            return Ok(None);
        };
        match self.approved_plan(&o).await? {
            Some(p) => Ok(Some((o.number, self.plan_view(p).await?))),
            None => Ok(None),
        }
    }

    /// Where `order`'s plans stand.
    pub(crate) async fn plan_state(&self, order: uuid::Uuid) -> Result<PlanState> {
        let plans = slath_db::work_orders::plans(&self.pool, order).await?;
        Ok(PlanState {
            newest: plans.last().map(|p| p.version),
            approved: plans
                .iter()
                .rev()
                .find(|p| p.approved_at.is_some())
                .map(|p| p.version),
        })
    }

    async fn plan_view(&self, plan: Plan) -> Result<PlanView> {
        let name = |id: Option<UserId>| async move {
            Ok::<_, ServiceError>(match id {
                Some(id) => slath_db::users::get(&self.pool, id).await?.map(|u| u.name),
                None => None,
            })
        };
        Ok(PlanView {
            author: name(plan.author_id).await?,
            approver: name(plan.approved_by).await?,
            criteria: criteria_of(&plan),
            plan,
        })
    }

    /// The plan versions of order `number`, oldest first, for the order's
    /// readers.
    pub async fn work_order_plans(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<Vec<PlanView>> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::Forbidden);
        }
        let mut out = Vec::new();
        for p in slath_db::work_orders::plans(&self.pool, view.order.id).await? {
            out.push(self.plan_view(p).await?);
        }
        Ok(out)
    }

    /// [`Services::submit_work_order_plan`] from a JSON body, read only
    /// once the subject may submit.
    pub async fn submit_work_order_plan_json(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
        body: &[u8],
    ) -> Result<PlanView> {
        self.plan_writer(subject, (ns, repo), number).await?;
        let p: NewPlanInput = serde_json::from_slice(body).map_err(|e| {
            ServiceError::invalid("body", "invalid", format!("This isn't a valid plan: {e}."))
        })?;
        self.submit_work_order_plan(subject, (ns, repo), number, &p)
            .await
    }

    /// The order `number` if the subject may write its plans: a person with
    /// write access, or the order's own task token.
    async fn plan_writer(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<(crate::repos::RepoAccess, WorkOrder)> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::NotFound);
        }
        let task = matches!(
            subject,
            Subject::User {
                credential: Credential::Task { .. },
                ..
            }
        );
        let person = matches!(
            subject,
            Subject::User {
                kind: UserKind::Human,
                state: UserState::Active,
                ..
            }
        );
        if !task && !person {
            return Err(ServiceError::Forbidden);
        }
        let a = self
            .task_clear(subject, a, TaskItem::Order(view.order.id))
            .await?;
        if !a.can(subject, Action::WorkOrderPlan) {
            return Err(ServiceError::Forbidden);
        }
        Ok((a, view.order))
    }

    /// Adds a plan version to order `number`. Refused for ended orders,
    /// orders that ask for no plan, secrets, and paths outside the order's
    /// own scope.
    pub async fn submit_work_order_plan(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
        p: &NewPlanInput,
    ) -> Result<PlanView> {
        let (a, order) = self.plan_writer(subject, (ns, repo), number).await?;
        if order.state != "open" {
            return Err(crate::work_orders::ended(
                &order,
                "This work order has ended, so its plan can't change.",
            ));
        }
        if order.plan == PlanMode::None.as_str() {
            return Err(ServiceError::coded(
                ConflictCode::Plan,
                "This work order asks for no plan.",
            ));
        }
        let mut errors = Vec::new();
        let approach = text_field("/approach", Some(&p.approach), TEXT_MAX_BYTES, &mut errors);
        if approach.is_none() {
            errors.push(FieldError::new(
                "/approach",
                "required",
                "Say how the work will be done.",
            ));
        }
        let questions = text_field(
            "/questions",
            p.questions.as_deref(),
            TEXT_MAX_BYTES,
            &mut errors,
        );
        let paths = globs("/paths", &p.paths, &mut errors);
        if !order.scope.is_empty() {
            for (i, g) in paths.iter().enumerate() {
                if invalid_glob(g).is_none() && !glob_within(g, &order.scope) {
                    errors.push(FieldError::new(
                        &format!("/paths/{i}"),
                        "outside_scope",
                        format!(
                            "{g:?} isn't inside the work order's scope ({}).",
                            order.scope.join(", ")
                        ),
                    ));
                }
            }
        }
        let tests = globs("/tests", &p.tests, &mut errors);
        let mut criteria = Vec::new();
        if p.criteria.len() > CRITERIA_MAX {
            errors.push(FieldError::new(
                "/criteria",
                "too_many",
                format!("Name at most {CRITERIA_MAX} criteria."),
            ));
        }
        for (i, c) in p.criteria.iter().enumerate() {
            let field = format!("/criteria/{i}/text");
            let Some(text) = text_field(&field, Some(&c.text), CRITERION_MAX_BYTES, &mut errors)
            else {
                errors.push(FieldError::new(&field, "required", "Say what must hold."));
                continue;
            };
            let context = c
                .context
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty());
            if context.is_some_and(|c| c.len() > 255 || c.chars().any(char::is_control)) {
                errors.push(FieldError::new(
                    &format!("/criteria/{i}/context"),
                    "invalid",
                    "Name a status context of up to 255 bytes.",
                ));
            }
            criteria.push(Criterion {
                text,
                context: context.map(str::to_owned),
            });
        }
        if !errors.is_empty() {
            return Err(ServiceError::Invalid(errors));
        }
        let approach = approach.unwrap_or_default();
        let mut texts = vec![("/approach".to_owned(), approach.as_str())];
        if let Some(q) = &questions {
            texts.push(("/questions".to_owned(), q.as_str()));
        }
        for (i, c) in criteria.iter().enumerate() {
            texts.push((format!("/criteria/{i}/text"), c.text.as_str()));
        }
        self.refuse_secrets(texts)?;

        let Subject::User { id: author, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let origin = self.origin_of(subject, &a.repo).await?;
        let criteria_json = serde_json::to_value(&criteria).map_err(ServiceError::internal)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let plan = slath_db::work_orders::insert_plan(
            &mut tx,
            &NewPlan {
                order_id: order.id,
                author_id: *author,
                origin: origin.as_str(),
                approach: &approach,
                paths: &paths,
                tests: &tests,
                criteria: &criteria_json,
                questions: questions.as_deref(),
            },
        )
        .await?;
        // A task token's request is an order event already.
        if !matches!(
            subject,
            Subject::User {
                credential: Credential::Task { .. },
                ..
            }
        ) {
            slath_db::work_orders::insert_event(
                &mut *tx,
                order.id,
                ("work_order.plan", "allowed", None),
                Some(&format!("plan v{}", plan.version)),
                Some(*author),
            )
            .await?;
        }
        self.plan_timeline(&mut tx, &order, *author, "plan_submitted", plan.version)
            .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.webhook_work_order(Some(*author), order.id, "planned")
            .await;
        self.plan_view(plan).await
    }

    /// Approves plan `version` of order `number`: a person with write
    /// access, the newest version only, once. Audited.
    pub async fn approve_work_order_plan(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
        version: i32,
    ) -> Result<PlanView> {
        let (a, view) = self.work_order(subject, (ns, repo), number).await?;
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::NotFound);
        }
        let me = match subject {
            Subject::User {
                id,
                kind: UserKind::Human,
                state: UserState::Active,
                credential: Credential::Session | Credential::Token { .. },
                ..
            } => *id,
            Subject::User { .. } => return Err(ServiceError::Forbidden),
            _ => return Err(ServiceError::Unauthenticated),
        };
        if !a.can(subject, Action::WorkOrderPlan) {
            return Err(ServiceError::Forbidden);
        }
        let order = view.order;
        let plans = slath_db::work_orders::plans(&self.pool, order.id).await?;
        let Some(target) = plans.iter().find(|p| p.version == version) else {
            return Err(ServiceError::NotFound);
        };
        if order.state != "open" {
            return Err(crate::work_orders::ended(
                &order,
                "This work order has ended, so its plan can't be approved.",
            ));
        }
        if target.approved_at.is_some() {
            return Err(ServiceError::coded(
                ConflictCode::Approved,
                format!("Plan v{version} is approved already."),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let Some(plan) =
            slath_db::work_orders::approve_plan(&mut *tx, order.id, version, me).await?
        else {
            let newest = plans.iter().map(|p| p.version).max();
            return Err(Conflict::new(
                ConflictCode::Version,
                format!("Plan v{version} isn't the newest version; approve the newest one."),
            )
            .with("newest_version", newest)
            .into());
        };
        slath_db::work_orders::insert_event(
            &mut *tx,
            order.id,
            ("work_order.plan_approve", "allowed", None),
            Some(&format!("plan v{version}")),
            Some(me),
        )
        .await?;
        self.plan_timeline(&mut tx, &order, me, "plan_approved", version)
            .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit(
            subject,
            "work_order.plan_approve",
            Target::new("work_order", Some(order.id)).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": number, "version": version}),
        )
        .await;
        self.webhook_work_order(Some(me), order.id, "plan_approved")
            .await;
        self.plan_view(plan).await
    }

    /// Whether the subject may write a plan for `order` in the UI, or
    /// approve one: a person with write access while the order is open
    /// and asks for a plan.
    pub fn may_plan(subject: &Subject, a: &crate::repos::RepoAccess, order: &WorkOrder) -> bool {
        matches!(
            subject,
            Subject::User {
                kind: UserKind::Human,
                state: UserState::Active,
                ..
            }
        ) && a.can(subject, Action::WorkOrderPlan)
            && order.state == "open"
            && order.plan != PlanMode::None.as_str()
    }

    /// Records a plan event in the order's target's timeline.
    async fn plan_timeline(
        &self,
        tx: &mut sqlx::PgConnection,
        order: &WorkOrder,
        actor: UserId,
        kind: &str,
        version: i32,
    ) -> Result<()> {
        let (subject_kind, id) = match (order.issue_id, order.mr_id) {
            (Some(i), _) => ("issue", i),
            (_, Some(m)) => ("merge_request", m),
            _ => return Ok(()),
        };
        slath_db::issues::insert_event(
            &mut *tx,
            order.repo_id,
            subject_kind,
            id,
            Some(actor),
            kind,
            &serde_json::json!({"order": order.number, "version": version}),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_refuse_unknown_fields_and_name_their_modes() {
        let p: NewPlanInput = serde_json::from_str(
            r#"{"approach":"a","paths":["src/**"],"criteria":[{"text":"t","context":"ci"}]}"#,
        )
        .unwrap();
        assert_eq!(p.criteria[0].context.as_deref(), Some("ci"));
        assert!(serde_json::from_str::<NewPlanInput>(r#"{"approach":"a","steps":[]}"#).is_err());
        assert!(
            serde_json::from_str::<NewPlanInput>(r#"{"approach":"a","criteria":[{"x":1}]}"#)
                .is_err()
        );
        for m in [PlanMode::None, PlanMode::Optional, PlanMode::Required] {
            assert_eq!(PlanMode::parse(m.as_str()), Some(m));
        }
        let s = PlanState {
            newest: Some(2),
            approved: Some(1),
        };
        assert_eq!(s.waiting(), Some(2));
        assert_eq!(PlanState::default().waiting(), None);
    }
}
