// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose code a CI run executes. Only a trusted run gets secrets and starts
//! without approval.
//!
//! People vouch for what they push. They don't for what a click has Slath
//! do to a branch, such as updating it from its target: the code on it is
//! still that of whoever pushed it.
//!
//! What they may do is looked at when the run is created, and again before
//! a runner gets one of its jobs: that can be much later, and they may have
//! left meanwhile.

use slath_core::authz::{Role, UserKind};
use slath_core::ids::{RepoId, RunId, UserId};
use slath_db::ci_runs as db;
use slath_db::repos::Repo;

use crate::Services;
use crate::error::Result;

/// The most updates of a branch that are looked at. After more clicks
/// without a push between them, it counts as external.
const MAX_UPDATES: i64 = 100;

impl Services {
    /// On whose word the code at the head of a branch or tag, maybe of a
    /// fork, is trusted in `repo`: that of whoever last pushed or merged
    /// it, and of everyone for whom Slath has updated it since. `None` if
    /// one of them can't vouch for it, or if the log doesn't tell.
    pub(crate) async fn vouchers_of_head(
        &self,
        repo: &Repo,
        head_of: (RepoId, &[u8]),
        head: &str,
    ) -> Result<Option<Vec<UserId>>> {
        let pushers = self.pushers_of_head(head_of, head).await?;
        // Deploy keys and deleted accounts have no ID.
        let people: Option<Vec<UserId>> = pushers.and_then(|all| all.into_iter().collect());
        match people {
            Some(people) if self.can_vouch(repo, &people).await? => Ok(Some(people)),
            _ => Ok(None),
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

    /// On whose word a run is still trusted: `None` if one of those who
    /// vouched for it couldn't do so now, or if it never was.
    pub(crate) async fn still_vouched_by(&self, run: RunId) -> Result<Option<Vec<UserId>>> {
        let Some((repo, people)) = slath_db::ci_tasks::vouched_by(&self.pool, run).await? else {
            return Ok(None);
        };
        let Some(repo) = slath_db::repos::get(&self.pool, repo).await? else {
            return Ok(None);
        };
        Ok(self.can_vouch(&repo, &people).await?.then_some(people))
    }

    /// Only people who may write now can, and bots if the repository says
    /// so.
    async fn can_vouch(&self, repo: &Repo, people: &[UserId]) -> Result<bool> {
        for person in people {
            let Some(user) = slath_db::users::get(&self.pool, *person).await? else {
                return Ok(false);
            };
            let subject = crate::notifications::user_subject(user.id, &user);
            let role = self.effective_role(&subject, repo).await?;
            let may_write = role.is_some_and(|role| role >= Role::Write);
            if !may_write
                || (user.kind != UserKind::Human && !db::trusts_bots(&self.pool, repo.id).await?)
            {
                return Ok(false);
            }
        }
        Ok(!people.is_empty())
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
