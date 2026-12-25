// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose code a CI run executes. Only a trusted run gets secrets and starts
//! without approval.
//!
//! People vouch for what they push. They don't for what a click has Slath
//! do to a branch, such as updating it from its target: the code on it is
//! still that of whoever pushed it.

use slath_core::authz::{Role, UserKind};
use slath_core::ids::{RepoId, UserId};
use slath_db::ci_runs as db;
use slath_db::repos::Repo;

use crate::Services;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trust {
    Trusted,
    /// It gets no secrets, and someone has to approve it.
    External,
}

impl Trust {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::External => "external",
        }
    }
}

/// The most updates of a branch that are looked at. After more clicks
/// without a push between them, it counts as external.
const MAX_UPDATES: i64 = 100;

impl Services {
    /// Whether the code at the head of a branch or tag, maybe of a fork, is
    /// trusted in `repo`: whoever last pushed or merged it must be, and
    /// everyone for whom Slath has updated it since. If the log doesn't
    /// tell, it isn't.
    pub(crate) async fn trust_of_head(
        &self,
        repo: &Repo,
        (source, name): (RepoId, &[u8]),
        head: &str,
    ) -> Result<Trust> {
        match self.pushers_of_head((source, name), head).await? {
            Some(pushers) => self.trust_of_people(repo, &pushers).await,
            None => Ok(Trust::External),
        }
    }

    /// Everyone who has had a part in the head of a branch or tag, if the
    /// log tells.
    pub(crate) async fn pushers_of_head(
        &self,
        (source, name): (RepoId, &[u8]),
        head: &str,
    ) -> Result<Option<Vec<Option<UserId>>>> {
        let log = slath_db::refs::pushers_of_head(&self.pool, source, name, head, MAX_UPDATES);
        Ok(log.await?)
    }

    /// Only people who may write now are trusted, and bots if the
    /// repository says so. Deploy keys and deleted accounts aren't.
    async fn trust_of_people(&self, repo: &Repo, people: &[Option<UserId>]) -> Result<Trust> {
        for person in people {
            let user = match person {
                Some(id) => slath_db::users::get(&self.pool, *id).await?,
                None => None,
            };
            let Some(user) = user else {
                return Ok(Trust::External);
            };
            let subject = crate::notifications::user_subject(user.id, &user);
            let role = self.effective_role(&subject, repo).await?;
            let may_write = role.is_some_and(|role| role >= Role::Write);
            let is_trusted = may_write
                && (user.kind == UserKind::Human || db::trusts_bots(&self.pool, repo.id).await?);
            if !is_trusted {
                return Ok(Trust::External);
            }
        }
        Ok(Trust::Trusted)
    }

    /// The name expressions see for who started a run; empty if nobody did,
    /// or the account is gone.
    pub(crate) async fn ci_actor(&self, id: Option<UserId>) -> Result<String> {
        let user = match id {
            Some(id) => slath_db::users::get(&self.pool, id).await?,
            None => None,
        };
        Ok(user.map(|user| user.name).unwrap_or_default())
    }
}
