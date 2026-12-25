// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners: how a machine becomes one.

use slath_auth::token::{self, CredentialKind};
use slath_core::Secret;
use slath_core::authz::{Action, Subject, UserState};
use slath_core::ids::{OrgId, RunnerId};
use slath_db::runners::{self as db, NewRunner, Runner, Scope};
use slath_runner_protocol::{Mode, Register, Registered};
use time::{Duration, OffsetDateTime};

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

/// A token with which one runner can register.
#[derive(Debug)]
pub struct Registration {
    pub token: Secret<String>,
    pub expires_at: OffsetDateTime,
}

impl Services {
    /// Makes a token with which a runner can register: for a repository its
    /// admins, for an organization its owners, for the instance site
    /// administrators. Everyone else is told no more than usual.
    pub async fn create_runner_registration(
        &self,
        subject: &Subject,
        scope: RunnerScope<'_>,
    ) -> Result<Registration> {
        let Subject::User { id: by, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let scope = match scope {
            RunnerScope::Repo(ns, repo) => {
                let action = Action::RepoSettings;
                let a = self.repo_access(subject, ns, repo, action).await?;
                Scope::Repo(a.repo.id)
            }
            RunnerScope::Org(org) => Scope::Org(org),
            RunnerScope::Instance => Scope::Instance,
        };
        self.may_add_runner(subject, scope).await?;
        let token = token::new_credential(CredentialKind::RunnerRegistration)
            .map_err(ServiceError::internal)?;
        let hash = token::storage_hash(token.expose());
        let expires_at = OffsetDateTime::now_utc() + REGISTRATION_VALID;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        db::add_registration(&mut tx, &hash, scope, *by, expires_at).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let nothing = serde_json::json!({});
        self.audit(subject, "runner.token_create", target(scope), nothing)
            .await;
        Ok(Registration { token, expires_at })
    }

    async fn may_add_runner(&self, subject: &Subject, scope: Scope) -> Result<()> {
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
        let hash = token::storage_hash(given);
        let Some((scope, created_by)) = db::registration(&self.pool, &hash).await? else {
            return Err(ServiceError::Unauthenticated);
        };
        let creator = slath_db::users::get(&self.pool, created_by).await?;
        let creator = creator.filter(|user| user.state == UserState::Active);
        let Some(creator) = creator.map(|user| user_subject(created_by, &user)) else {
            return Err(ServiceError::Unauthenticated);
        };
        match self.may_add_runner(&creator, scope).await {
            Err(ServiceError::Forbidden | ServiceError::NotFound) => {
                return Err(ServiceError::Unauthenticated);
            }
            other => other?,
        }
        let credential =
            token::new_credential(CredentialKind::RunnerToken).map_err(ServiceError::internal)?;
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
            os: &request.os,
            arch: &request.arch,
            version: &request.version,
            credential_hash: &token::storage_hash(credential.expose()),
            created_by,
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        // Another machine may have been faster.
        if !db::take_registration(&mut *tx, &hash).await? {
            return Err(ServiceError::Unauthenticated);
        }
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
fn target(scope: Scope) -> Target {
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
