// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners: how a machine becomes one.

use slath_auth::token::{self, CredentialKind};
use slath_core::Secret;
use slath_core::authz::{Action, Subject, UserState};
use slath_core::ids::{OrgId, RunnerId};
use slath_db::ci_tasks::Lost;
use slath_db::runners::{self as db, Listed, NewRunner, Runner, Scope};
use slath_runner_protocol::{Mode, Register, Registered};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::Services;
use crate::audit::Target;
use crate::error::{FieldError, Result, ServiceError};
use crate::notifications::user_subject;

/// How long a registration token can be used.
const REGISTRATION_VALID: Duration = Duration::hours(1);
const MAX_LABELS: usize = 50;

/// Whose jobs a new runner is to get.
#[derive(Debug, Clone, Copy)]
pub enum RunnerScope<'a> {
    Instance,
    Org(OrgId),
    Repo(&'a str, &'a str),
}

/// What the server decides about a runner; the rest is up to its machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunnerChange {
    pub accepts_external: Option<bool>,
    pub is_disabled: Option<bool>,
}

/// A token with which one runner can register.
#[derive(Debug)]
pub struct Registration {
    /// Names the token without telling it.
    pub id: Uuid,
    pub token: Secret<String>,
    pub expires_at: OffsetDateTime,
}

impl Services {
    /// Makes a token with which a runner can register: for a repository its
    /// admins, for an organization its owners, for the instance site
    /// administrators. Everyone else is told no more than usual.
    ///
    /// With `accepts_external`, the runner gets code from outside right
    /// away, if it runs jobs in containers.
    pub async fn create_runner_registration(
        &self,
        subject: &Subject,
        scope: RunnerScope<'_>,
        accepts_external: bool,
    ) -> Result<Registration> {
        let Subject::User { id: by, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let scope = self.managed_runners(subject, scope).await?;
        let token = token::new_credential(CredentialKind::RunnerRegistration)
            .map_err(ServiceError::internal)?;
        let hash = token::storage_hash(token.expose());
        let expires_at = OffsetDateTime::now_utc() + REGISTRATION_VALID;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let id = Uuid::now_v7();
        db::add_registration(
            &mut tx,
            (id, &hash),
            scope,
            *by,
            expires_at,
            accepts_external,
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let data = match accepts_external {
            true => serde_json::json!({"accepts_external": true}),
            false => serde_json::json!({}),
        };
        self.audit(subject, "runner.token_create", target(scope), data)
            .await;
        Ok(Registration {
            id,
            token,
            expires_at,
        })
    }

    pub(crate) async fn managed_runners(
        &self,
        subject: &Subject,
        of: RunnerScope<'_>,
    ) -> Result<Scope> {
        let scope = match of {
            RunnerScope::Repo(ns, repo) => {
                let action = Action::RepoSettings;
                let a = self.repo_access(subject, ns, repo, action).await?;
                Scope::Repo(a.repo.id)
            }
            RunnerScope::Org(org) => Scope::Org(org),
            RunnerScope::Instance => Scope::Instance,
        };
        self.may_manage_runners(subject, scope).await?;
        Ok(scope)
    }

    /// The runners that belong to exactly this, for whoever could add one.
    pub async fn ci_runners(&self, by: &Subject, of: RunnerScope<'_>) -> Result<Vec<Listed>> {
        let scope = self.managed_runners(by, of).await?;
        Ok(db::list(&self.pool, scope, None).await?)
    }

    pub(crate) async fn one_runner(&self, scope: Scope, id: RunnerId) -> Result<Listed> {
        let found = db::list(&self.pool, scope, Some(id)).await?;
        found.into_iter().next().ok_or(ServiceError::NotFound)
    }

    /// A disabled runner gets no new jobs and finishes those it has.
    pub async fn update_ci_runner(
        &self,
        by: &Subject,
        of: RunnerScope<'_>,
        id: RunnerId,
        change: RunnerChange,
    ) -> Result<Listed> {
        let scope = self.managed_runners(by, of).await?;
        let runner = self.one_runner(scope, id).await?.runner;
        if change.accepts_external == Some(true) && runner.mode == "host" {
            let message = "This runner works directly on its machine, so nothing would keep \
                           foreign code away from it. Register one that uses containers.";
            let field = "accept_external_jobs";
            return Err(ServiceError::invalid(field, "host_mode", message));
        }
        if change.accepts_external == Some(true) && runner.is_next_to_server {
            let message = "This runner is on the same machine as Slath. If foreign code broke out \
                           of its container there, it could reach every repository. Use a runner \
                           on another machine, or in a virtual one.";
            let field = "accept_external_jobs";
            return Err(ServiceError::invalid(field, "next_to_server", message));
        }
        let (external, disabled) = (change.accepts_external, change.is_disabled);
        if db::update(&self.pool, id, external, disabled).await? {
            let data = serde_json::json!({
                "runner": id.to_string(),
                "name": runner.name,
                "accept_external_jobs": external.unwrap_or(runner.accepts_external),
                "disabled": disabled.unwrap_or(runner.is_disabled),
            });
            self.audit(by, "runner.update", target(scope), data).await;
            // It may get a job now that it didn't before.
            self.ci_news.spread();
        }
        self.one_runner(scope, id).await
    }

    /// Removes a runner. It's locked out at once, and so are its jobs: they
    /// go to another runner if they hadn't started, and fail otherwise.
    pub async fn delete_ci_runner(
        &self,
        by: &Subject,
        of: RunnerScope<'_>,
        id: RunnerId,
    ) -> Result<()> {
        let scope = self.managed_runners(by, of).await?;
        let runner = self.one_runner(scope, id).await?.runner;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // No job is assigned to it in between.
        slath_db::ci_tasks::lock_assignment(&mut *tx).await?;
        let is_waiting = crate::ci_reports::lose(&mut tx, Lost::Of(id)).await?;
        db::delete(&mut *tx, id).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let data = serde_json::json!({"runner": id.to_string(), "name": runner.name});
        self.audit(by, "runner.delete", target(scope), data).await;
        if is_waiting {
            self.ci_news.spread();
        }
        Ok(())
    }

    /// Whether a runner that names its machine like this is on the server's.
    pub(crate) fn is_this_machine(&self, name: Option<&str>) -> bool {
        name.is_some() && name == self.machine.as_deref()
    }

    /// Whether anything was heard of a runner lately.
    #[must_use]
    pub fn is_online(&self, runner: &Runner) -> bool {
        let limits = &self.config.limits;
        let idle = self.config.ci.task_idle_timeout.get();
        let idle = idle.max(limits.ci_task_wait.get() * 2);
        let since = |at: OffsetDateTime| OffsetDateTime::now_utc() - at;
        runner.last_seen_at.is_some_and(|at| since(at) <= idle)
    }

    async fn may_manage_runners(&self, subject: &Subject, scope: Scope) -> Result<()> {
        match scope {
            Scope::Repo(id) => {
                let action = Action::RepoSettings;
                self.repo_access_by_id(subject, id, action).await.map(drop)
            }
            Scope::Org(org) => self.require_org_owner(subject, org).await.map(drop),
            Scope::Instance if crate::bot_control::site_admin(subject) => Ok(()),
            Scope::Instance => Err(ServiceError::NotFound),
        }
    }

    /// Makes a machine a runner, for whoever has a registration token. A
    /// request with mistakes doesn't use it up. A token of somebody who has
    /// lost the right to make one is as good as none.
    pub async fn register_runner(&self, request: &Register) -> Result<Registered> {
        let given = request.token.expose();
        if token::token_kind(given) != Some(CredentialKind::RunnerRegistration) {
            return Err(ServiceError::Unauthenticated);
        }
        let mistakes = mistakes(request);
        if !mistakes.is_empty() {
            return Err(ServiceError::Invalid(mistakes));
        }
        let is_next_to_server = self.is_this_machine(request.machine.as_deref());
        if is_next_to_server && request.mode == Mode::Host {
            let message = "Slath runs on this machine, too, and nothing would keep the jobs from \
                           it. Leave out `--host`, so that they run in containers, or use another \
                           machine.";
            return Err(ServiceError::invalid("mode", "next_to_server", message));
        }
        let hash = token::storage_hash(given);
        let Some((scope, created_by)) = db::registration(&self.pool, &hash).await? else {
            return Err(ServiceError::Unauthenticated);
        };
        let creator = slath_db::users::get(&self.pool, created_by).await?;
        let creator = creator.filter(|user| user.state == UserState::Active);
        let Some(creator) = creator.map(|user| user_subject(created_by, &user)) else {
            return Err(ServiceError::Unauthenticated);
        };
        match self.may_manage_runners(&creator, scope).await {
            Err(ServiceError::Forbidden | ServiceError::NotFound | ServiceError::Blocked) => {
                return Err(ServiceError::Unauthenticated);
            }
            other => other?,
        }
        let credential =
            token::new_credential(CredentialKind::RunnerToken).map_err(ServiceError::internal)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // Another machine may have been faster.
        let Some(registration) = db::take_registration(&mut *tx, &hash).await? else {
            return Err(ServiceError::Unauthenticated);
        };
        let id = RunnerId::new();
        let runner = NewRunner {
            id,
            scope,
            name: &request.name,
            labels: &request.labels,
            mode: match request.mode {
                Mode::Container => "container",
                Mode::Host => "host",
            },
            is_ephemeral: request.ephemeral,
            is_next_to_server,
            os: &request.os,
            arch: &request.arch,
            version: &request.version,
            credential_hash: &token::storage_hash(credential.expose()),
            created_by,
            registration,
        };
        db::insert(&mut *tx, &runner).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let data = serde_json::json!({
            "runner": id.to_string(),
            "name": runner.name,
            "mode": runner.mode,
        });
        self.audit(&creator, "runner.register", target(scope), data)
            .await;
        Ok(Registered {
            runner: id.to_string(),
            credential: slath_runner_protocol::Secret::new(credential.expose().as_str()),
        })
    }

    /// The runner with this credential, also if it's disabled.
    pub async fn authenticate_runner(&self, credential: &str) -> Result<Option<Runner>> {
        if token::token_kind(credential) != Some(CredentialKind::RunnerToken) {
            return Ok(None);
        }
        let hash = token::storage_hash(credential);
        Ok(db::by_credential(&self.pool, &hash).await?)
    }
}

/// What the audit log shows as changed.
pub(crate) fn target(scope: Scope) -> Target {
    match scope {
        Scope::Instance => Target::new("instance", None),
        Scope::Org(id) => Target::org(*id.as_uuid()),
        Scope::Repo(id) => Target::repo(*id.as_uuid()),
    }
}

/// Everything that's wrong with what a runner says about itself. Jobs name
/// labels in workflow files, so those are plain words.
fn mistakes(request: &Register) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let mut check = |field: &str, is_fine: bool, message: &str| {
        if !is_fine {
            errors.push(FieldError::new(field, "invalid", message));
        }
    };
    let is_text = |text: &str, most: usize| {
        !text.trim().is_empty()
            && text.chars().count() <= most
            && !text.chars().any(char::is_control)
    };
    let name = "Give it a name of at most 100 characters.";
    check("name", is_text(&request.name, 100), name);
    for (field, text) in [
        ("version", &request.version),
        ("os", &request.os),
        ("arch", &request.arch),
    ] {
        check(field, is_text(text, 50), "Must have 1 to 50 characters.");
    }
    let count = request.labels.len();
    let labels = format!("Give it 1 to {MAX_LABELS} labels.");
    check("labels", (1..=MAX_LABELS).contains(&count), &labels);
    let is_label = |label: &String| {
        label.len() <= 100
            && !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
    };
    let labels = "A label has at most 100 letters, digits, and `-_.:/`.";
    check("labels", request.labels.iter().all(is_label), labels);
    errors
}
