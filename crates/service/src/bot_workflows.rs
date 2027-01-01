// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agents that run as CI jobs. The managers of a bot name workflows it
//! trusts. A job of such a workflow signs in with its identity, for as long
//! as it runs, and can do one thing: claim the bot's work orders. Nobody has
//! to keep one of the bot's tokens as a secret for that.

use serde::Deserialize;
use slath_auth::oidc::{Jwks, signed};
use slath_core::authz::{Credential, Scope, Subject, UserKind, UserState};
use slath_core::ids::{RepoId, TokenId};
use slath_db::bot_workflows::{self as db, BotWorkflow};
use slath_workflow::{DIRECTORY, GITHUB_DIRECTORY, is_workflow_file};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::audit::Target;
use crate::error::{FieldError, Result, ServiceError};
use crate::repos::Resolved;
use crate::sessions::Session;

/// What an identity has to be for, followed by the name of the bot.
pub const AUDIENCE: &str = "work-orders:";

/// Most workflows that one bot can trust.
pub const MOST: usize = 20;

/// What an identity says that comes back to where it was made.
#[derive(Deserialize)]
struct Shown {
    iss: String,
    aud: String,
    exp: i64,
    jti: Uuid,
}

/// Whether a credential has the form of an identity rather than of a token.
#[must_use]
pub fn is_identity(raw: &str) -> bool {
    raw.starts_with("eyJ") && raw.bytes().filter(|byte| *byte == b'.').count() == 2
}

impl Services {
    /// The workflows whose jobs may claim the bot's work orders.
    pub async fn list_bot_workflows(
        &self,
        subject: &Subject,
        bot: &str,
    ) -> Result<Vec<BotWorkflow>> {
        let bot = self.managed_bot(subject, bot, Scope::UserRead).await?;
        Ok(db::of_bot(&self.pool, bot.id).await?)
    }

    /// Lets the jobs of a workflow claim the bot's work orders, like a new
    /// token would. A file without a directory is one of Slath's own.
    pub async fn add_bot_workflow(
        &self,
        session: &Session,
        bot: &str,
        (repo, file): (&str, &str),
    ) -> Result<()> {
        let subject = &session.subject;
        let bot = self.managed_bot(subject, bot, Scope::UserWrite).await?;
        self.require_sudo(session)?;
        let repo = repo.trim();
        let found = match repo.split_once('/') {
            Some((ns, name)) => match self.resolve_repo(subject, ns, name).await {
                Ok(Resolved::Repo(a)) => Some(a.repo.id),
                _ => None,
            },
            None => None,
        };
        let path = path_of(file.trim());
        let (Some(id), Some(path)) = (found, &path) else {
            let mut errors = Vec::new();
            if found.is_none() {
                let why = format!("There’s no repository {repo:?} you can see.");
                errors.push(FieldError::new("repo", "unknown", why));
            }
            if path.is_none() {
                let why = format!("Enter a file such as {DIRECTORY}/agent.yml.");
                errors.push(FieldError::new("path", "invalid", why));
            }
            return Err(ServiceError::Invalid(errors));
        };
        let most = i64::try_from(MOST).unwrap_or(i64::MAX);
        if !db::add(&self.pool, bot.id, id, path, most).await? {
            let why = format!("A bot can trust {MOST} workflows. Remove one first.");
            return Err(ServiceError::invalid("path", "too_many", why));
        }
        self.note_bot_workflow(subject, "bot.workflow_add", (&bot, id, path))
            .await;
        Ok(())
    }

    /// Takes the right to claim from a workflow. What its jobs have claimed
    /// already goes on until they end.
    pub async fn remove_bot_workflow(&self, subject: &Subject, bot: &str, id: Uuid) -> Result<()> {
        let bot = self.managed_bot(subject, bot, Scope::UserWrite).await?;
        let gone = db::remove(&self.pool, bot.id, id).await?;
        let (repo, path) = gone.ok_or(ServiceError::NotFound)?;
        self.note_bot_workflow(subject, "bot.workflow_remove", (&bot, repo, &path))
            .await;
        Ok(())
    }

    async fn note_bot_workflow(
        &self,
        subject: &Subject,
        action: &'static str,
        (bot, repo, path): (&slath_db::bots::Bot, RepoId, &str),
    ) {
        let target = Target::new("user", Some(*bot.id.as_uuid())).in_repo(*repo.as_uuid());
        let what = serde_json::json!({"name": bot.name, "path": path});
        self.audit(subject, action, target, what).await;
    }

    /// The bot that a running job acts for, with a right that only covers
    /// its work orders in the job's repository.
    pub(crate) async fn authenticate_identity(&self, raw: &str) -> Result<Option<Subject>> {
        let keys = slath_db::ci_identities::keys(&self.pool).await?;
        let keys: Vec<_> = keys.into_iter().map(|key| key.public_key).collect();
        let keys: Jwks = serde_json::from_value(serde_json::json!({"keys": keys}))
            .map_err(ServiceError::internal)?;
        let Ok(shown) = signed::<Shown>(raw, &keys) else {
            return Ok(None);
        };
        let is_ours = shown.iss == self.config.server.public_url.origin();
        let is_over = shown.exp <= OffsetDateTime::now_utc().unix_timestamp();
        let bot = shown.aud.strip_prefix(AUDIENCE);
        let (true, false, Some(bot)) = (is_ours, is_over, bot) else {
            return Ok(None);
        };
        // The signature only says that the job got it. Whether it still runs
        // and what the bot trusts now is in the database.
        let actor = db::actor(&self.pool, shown.jti, &shown.aud, bot).await?;
        let Some(actor) = actor else {
            return Ok(None);
        };
        let user = slath_db::users::get(&self.pool, actor.bot).await?;
        let user = user.filter(|u| u.state == UserState::Active && u.kind == UserKind::Bot);
        let Some(user) = user else {
            return Ok(None);
        };
        if self.bot_frozen(user.id, user.kind).await? {
            return Ok(None);
        }
        Ok(Some(Subject::User {
            id: user.id,
            kind: user.kind,
            state: user.state,
            is_site_admin: false,
            credential: Credential::Token {
                id: TokenId::from_uuid(shown.jti),
                scopes: vec![Scope::WorkOrdersClaim],
                repo_ids: Some(vec![actor.repo]),
                job: Some(actor.job),
            },
        }))
    }
}

/// The path of a workflow file, if it is one.
fn path_of(file: &str) -> Option<String> {
    let path = match file.contains('/') {
        true => file.to_owned(),
        false => format!("{DIRECTORY}/{file}"),
    };
    let (directory, name) = path.rsplit_once('/')?;
    let is_read = directory == DIRECTORY || directory == GITHUB_DIRECTORY;
    let is_short = path.len() <= 255 && !path.contains(char::is_control);
    (is_read && is_short && is_workflow_file(name)).then_some(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_one_that_slath_reads() {
        let agent = Some(".slath/workflows/agent.yml".to_owned());
        assert_eq!(path_of("agent.yml"), agent);
        assert_eq!(path_of(".slath/workflows/agent.yml"), agent);
        assert!(path_of(".github/workflows/agent.yaml").is_some());
        for wrong in [
            "",
            "agent",
            ".yml",
            "a/agent.yml",
            ".slath/workflows/x/a.yml",
        ] {
            assert_eq!(path_of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn identities_are_told_from_tokens_by_their_form() {
        assert!(is_identity("eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJ4In0.c2ln"));
        for other in ["", "slath_bot_x", "eyJ", "eyJ.a", "eyJ.a.b.c", "x.y.z"] {
            assert!(!is_identity(other), "{other}");
        }
    }
}
