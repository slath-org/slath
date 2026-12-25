// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The secrets and variables of CI: who sets them, and which of them a job
//! gets. Nobody can read a secret again.

use std::collections::BTreeMap;

use slath_core::Secret;
use slath_core::authz::{Action, Subject};
use slath_core::ids::{OrgId, RepoId};
use slath_db::ci_values::{self as db, Owner, SealedSecret, SecretInfo, Variable};
use slath_workflow::secrets::NamedSecrets;
use uuid::Uuid;

use crate::Services;
use crate::audit::Target;
use crate::error::{Result, ServiceError};

/// Whose secrets and variables a request is about.
#[derive(Debug, Clone, Copy)]
pub enum ValueOwner<'a> {
    Org(OrgId),
    Repo(&'a str, &'a str),
}

impl Services {
    /// Lets in the admins of a repository and the owners of an organization.
    pub async fn ci_value_owner(&self, subject: &Subject, of: ValueOwner<'_>) -> Result<Owner> {
        match of {
            ValueOwner::Repo(ns, repo) => {
                let action = Action::SecretsManage;
                let a = self.repo_access(subject, ns, repo, action).await?;
                Ok(Owner::Repo(a.repo.id))
            }
            ValueOwner::Org(org) => {
                self.require_org_owner(subject, org).await?;
                Ok(Owner::Org(org))
            }
        }
    }

    /// The names of the secrets.
    pub async fn ci_secrets(&self, by: &Subject, of: ValueOwner<'_>) -> Result<Vec<SecretInfo>> {
        let owner = self.ci_value_owner(by, of).await?;
        Ok(db::secrets(&self.pool, owner).await?)
    }

    pub async fn set_ci_secret(
        &self,
        by: &Subject,
        of: ValueOwner<'_>,
        name: &str,
        value: &Secret<String>,
    ) -> Result<()> {
        let owner = self.ci_value_owner(by, of).await?;
        let limits = &self.config.limits;
        check(name, value.expose(), limits.ci_secret_bytes.as_usize())?;
        if value.expose().is_empty() {
            return Err(ServiceError::invalid("value", "required", "Enter a value."));
        }
        let id = Uuid::now_v7();
        let plain = value.expose().as_bytes();
        let sealed = self.seal(plain, TABLE, COLUMN, &id.to_string()).await?;
        let secret = SealedSecret {
            id,
            name: name.to_owned(),
            value_enc: sealed.ciphertext,
            key_id: sealed.key_id,
        };
        let has_room = db::set_secret(&self.pool, owner, &secret, self.most_ci_values()).await?;
        self.require_room(has_room)?;
        self.audit_ci_value(by, "ci.secret_set", owner, name).await;
        Ok(())
    }

    pub async fn delete_ci_secret(
        &self,
        by: &Subject,
        of: ValueOwner<'_>,
        name: &str,
    ) -> Result<()> {
        let owner = self.ci_value_owner(by, of).await?;
        if !db::delete_secret(&self.pool, owner, name).await? {
            return Err(ServiceError::NotFound);
        }
        self.audit_ci_value(by, "ci.secret_delete", owner, name)
            .await;
        Ok(())
    }

    pub async fn ci_variables(&self, by: &Subject, of: ValueOwner<'_>) -> Result<Vec<Variable>> {
        let owner = self.ci_value_owner(by, of).await?;
        Ok(db::variables(&self.pool, owner).await?)
    }

    pub async fn set_ci_variable(
        &self,
        by: &Subject,
        of: ValueOwner<'_>,
        (name, value, expose_to_external): (&str, &str, bool),
    ) -> Result<()> {
        let owner = self.ci_value_owner(by, of).await?;
        let limits = &self.config.limits;
        check(name, value, limits.ci_variable_bytes.as_usize())?;
        let variable = (name, value, expose_to_external);
        let most = self.most_ci_values();
        let has_room = db::set_variable(&self.pool, owner, variable, most).await?;
        self.require_room(has_room)?;
        self.audit_ci_value(by, "ci.variable_set", owner, name)
            .await;
        Ok(())
    }

    pub async fn delete_ci_variable(
        &self,
        by: &Subject,
        of: ValueOwner<'_>,
        name: &str,
    ) -> Result<()> {
        let owner = self.ci_value_owner(by, of).await?;
        if !db::delete_variable(&self.pool, owner, name).await? {
            return Err(ServiceError::NotFound);
        }
        self.audit_ci_value(by, "ci.variable_delete", owner, name)
            .await;
        Ok(())
    }

    fn most_ci_values(&self) -> i64 {
        i64::try_from(self.config.limits.ci_values_per_owner).unwrap_or(i64::MAX)
    }

    fn require_room(&self, has_room: bool) -> Result<()> {
        if has_room {
            return Ok(());
        }
        let most = self.config.limits.ci_values_per_owner;
        let message = format!("There can be at most {most}. Delete one first.");
        Err(ServiceError::invalid("name", "too_many", message))
    }

    async fn audit_ci_value(&self, by: &Subject, action: &str, owner: Owner, name: &str) {
        let target = match owner {
            Owner::Org(id) => Target::org(*id.as_uuid()),
            Owner::Repo(id) => Target::repo(*id.as_uuid()),
        };
        let name = serde_json::json!({ "name": name });
        self.audit(by, action, target, name).await;
    }

    /// The secrets that a trusted job names, by name. `Err` inside says
    /// which one can't be read.
    pub(crate) async fn secrets_for_job(
        &self,
        tx: &mut sqlx::PgConnection,
        repo: RepoId,
        job: &serde_json::Value,
    ) -> Result<std::result::Result<BTreeMap<String, slath_runner_protocol::Secret>, String>> {
        let mut named = NamedSecrets::default();
        read_texts(job, &mut named);
        let names: Option<Vec<String>> = named.names().map(|all| all.iter().cloned().collect());
        if names.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Ok(BTreeMap::new()));
        }
        let mut secrets = BTreeMap::new();
        for secret in db::secrets_for(tx, repo, names.as_deref()).await? {
            let row = secret.id.to_string();
            let plain = self.open(&secret.value_enc, &secret.key_id, TABLE, COLUMN, &row);
            let text = plain.map(|plain| String::from_utf8(plain.expose().clone()));
            let Ok(Ok(text)) = text else {
                tracing::error!(secret = %secret.id, key = secret.key_id, "a CI secret can't be decrypted");
                return Ok(Err(secret.name));
            };
            secrets.insert(secret.name, slath_runner_protocol::Secret::new(text));
        }
        Ok(Ok(secrets))
    }
}

const TABLE: &str = "ci_secrets";
const COLUMN: &str = "value_enc";

/// The names that GitHub allows, in capital letters.
fn check(name: &str, value: &str, most: usize) -> Result<()> {
    let is_word = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
    let is_fine = name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.len() <= 64
        && name.chars().all(is_word);
    if !is_fine {
        let message = "Use up to 64 characters from A-Z, 0-9, and \"_\", with a letter first.";
        return Err(ServiceError::invalid("name", "invalid", message));
    }
    if name.starts_with("GITHUB_") || name.starts_with("SLATH_") {
        let message = "Names that start with GITHUB_ or SLATH_ belong to Slath.";
        return Err(ServiceError::invalid("name", "reserved", message));
    }
    if value.len() > most {
        let message = format!("Use at most {most} bytes.");
        return Err(ServiceError::invalid("value", "too_long", message));
    }
    if value.contains('\0') {
        let message = "A value can't contain null characters.";
        return Err(ServiceError::invalid("value", "invalid", message));
    }
    Ok(())
}

/// Reads every text of a job, wherever it stands.
fn read_texts(part: &serde_json::Value, named: &mut NamedSecrets) {
    match part {
        serde_json::Value::String(text) => named.read(text),
        serde_json::Value::Array(parts) => parts.iter().for_each(|part| read_texts(part, named)),
        serde_json::Value::Object(parts) => parts.values().for_each(|part| read_texts(part, named)),
        _ => {}
    }
}
