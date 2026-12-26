// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The secrets and variables of CI: who sets them, and which of them a job
//! gets. Nobody can read a secret again.

use std::collections::BTreeMap;

use slath_core::Secret;
use slath_core::authz::{Action, Subject};
use slath_core::ids::{OrgId, RepoId};
use slath_db::ci_values::{
    self as db, Owner, Rechosen, SealedSecret, SecretInfo, SecretRepos, Variable,
};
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

/// What to change about a secret. What's `None` stays as it is.
#[derive(Debug, Default)]
pub struct SecretChange<'a> {
    pub value: Option<&'a Secret<String>>,
    /// The repositories that get it, if it's an organization's.
    pub repos: Option<SecretRepos>,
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

    /// Sets a secret, or only which repositories of an organization get it:
    /// nobody can look its value up to send it again.
    pub async fn set_ci_secret(
        &self,
        by: &Subject,
        of: ValueOwner<'_>,
        name: &str,
        change: SecretChange<'_>,
    ) -> Result<()> {
        let owner = self.ci_value_owner(by, of).await?;
        let value = change.value.map(Secret::expose);
        let most = self.config.limits.ci_secret_bytes.as_usize();
        check(name, value.map_or("", String::as_str), most)?;
        let no_value = || ServiceError::invalid("value", "required", "Enter a value.");
        if value.is_some_and(String::is_empty) {
            return Err(no_value());
        }
        let repos = match change.repos {
            Some(repos) => Some(self.chosen_repos(owner, repos).await?),
            None => None,
        };
        let sealed = match value {
            Some(value) => Some(self.seal_ci_secret(name, value).await?),
            None => None,
        };

        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let before = db::lock_secret(&mut *tx, owner, name).await?;
        if before.is_none() && matches!(owner, Owner::Org(_)) {
            // `Some(None)` is all of them.
            let is_chosen =
                matches!(&repos, Some(repos) if repos.as_ref().is_none_or(|all| !all.is_empty()));
            if !is_chosen {
                let message = "Choose which repositories get it.";
                return Err(ServiceError::invalid("repositories", "required", message));
            }
        }
        let id = match (&sealed, before) {
            (Some(secret), _) => {
                let most = self.most_ci_values();
                self.require_room(db::set_secret(&mut *tx, owner, secret, most).await?)?;
                secret.id
            }
            (None, Some(id)) => id,
            (None, None) => return Err(no_value()),
        };
        let rechosen = match &repos {
            Some(repos) => Some(db::choose_repos(&mut tx, id, repos.as_deref()).await?),
            None => None,
        };
        tx.commit().await.map_err(ServiceError::internal)?;

        if sealed.is_some() {
            self.audit_ci_value(by, "ci.secret_set", owner, name).await;
        }
        if let (Some(repos), Some(Rechosen { added, removed })) = (repos, rechosen) {
            let data = serde_json::json!({
                "name": name, "all": repos.is_none(), "added": added, "removed": removed,
            });
            self.audit(by, "ci.secret_repositories", target(owner), data)
                .await;
        }
        Ok(())
    }

    /// The names of an organization's repositories to choose from for a
    /// secret, the `chosen` ones first, and whether there are more.
    pub async fn repos_for_ci_secret(
        &self,
        by: &Subject,
        org: OrgId,
        chosen: &[String],
    ) -> Result<(Vec<String>, bool)> {
        self.ci_value_owner(by, ValueOwner::Org(org)).await?;
        let most = self.config.limits.ci_repositories_per_secret;
        let limit = i64::try_from(most + 1).unwrap_or(i64::MAX);
        let mut names = db::repo_names(&self.pool, org, chosen, limit).await?;
        let has_more = names.len() > most;
        names.truncate(most);
        Ok((names, has_more))
    }

    async fn seal_ci_secret(&self, name: &str, value: &str) -> Result<SealedSecret> {
        let id = Uuid::now_v7();
        let sealed = self
            .seal(value.as_bytes(), TABLE, COLUMN, &id.to_string())
            .await?;
        Ok(SealedSecret {
            id,
            name: name.to_owned(),
            value_enc: sealed.ciphertext,
            key_id: sealed.key_id,
        })
    }

    /// The chosen repositories of an organization; `None` for all.
    async fn chosen_repos(&self, owner: Owner, repos: SecretRepos) -> Result<Option<Vec<RepoId>>> {
        let wrong = |code, message: String| ServiceError::invalid("repositories", code, message);
        let Owner::Org(org) = owner else {
            let message = "Only a secret of an organization has repositories to choose.";
            return Err(wrong("not_allowed", message.to_owned()));
        };
        let SecretRepos::Chosen(names) = repos else {
            return Ok(None);
        };
        let most = self.config.limits.ci_repositories_per_secret;
        if names.len() > most {
            let message = format!("Choose at most {most}, or all of them.");
            return Err(wrong("too_many", message));
        }
        let found = db::repos_named(&self.pool, org, &names).await?;
        let is_found = |name: &&String| found.iter().any(|(_, n)| n.eq_ignore_ascii_case(name));
        if let Some(name) = names.iter().find(|name| !is_found(name)) {
            let message = format!("The organization has no repository \"{name}\".");
            return Err(wrong("unknown", message));
        }
        Ok(Some(found.into_iter().map(|(id, _)| id).collect()))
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
        let name = serde_json::json!({ "name": name });
        self.audit(by, action, target(owner), name).await;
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

fn target(owner: Owner) -> Target {
    match owner {
        Owner::Org(id) => Target::org(*id.as_uuid()),
        Owner::Repo(id) => Target::repo(*id.as_uuid()),
    }
}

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
