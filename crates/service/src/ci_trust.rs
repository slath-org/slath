// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose code a CI run executes. Only a trusted run gets secrets. It starts
//! without approval, and so does one with code of bots if the repository
//! says so, but only on a runner that's there for one job.
//!
//! People vouch for what they push. They don't for what a click has Slath
//! do to a branch, such as updating it from its target: the code on it is
//! still that of whoever pushed it.
//!
//! For a commit of somebody else, a person can do so as well, once it's
//! reviewed (see `ci_vouches`).
//!
//! What they may do is looked at when the run is created, and again before
//! a runner gets one of its jobs: that can be much later, and they may have
//! left meanwhile.

use slath_core::authz::{Role, UserKind};
use slath_core::ids::{RepoId, RunId, UserId};
use slath_db::ci_settings::{BotRuns, bot_runs};
use slath_db::repos::Repo;

use crate::Services;
use crate::error::Result;

/// The most updates of a branch that are looked at. After more clicks
/// without a push between them, it counts as external.
const MAX_UPDATES: i64 = 100;

/// What code may do, because of those who have had a part in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// They vouch for it.
    Trusted(Vec<UserId>),
    /// All may write, but some are bots, whose code the repository only
    /// lets run where nothing can be lost.
    Isolated(Vec<UserId>),
    External,
}

impl Standing {
    pub(crate) const fn is_external(&self) -> bool {
        !matches!(self, Self::Trusted(_))
    }

    /// On whose word it's trusted.
    pub(crate) fn vouched_by(&self) -> Option<&[UserId]> {
        match self {
            Self::Trusted(people) => Some(people),
            _ => None,
        }
    }

    pub(crate) fn isolated_for(&self) -> Option<&[UserId]> {
        match self {
            Self::Isolated(people) => Some(people),
            _ => None,
        }
    }
}

impl Services {
    /// What the code at the head of a branch or tag, maybe of a fork, may do
    /// in `repo`. That depends on whoever last pushed or merged it, and on
    /// everyone for whom Slath has updated it since. If the log doesn't tell
    /// who that is, it's external.
    pub(crate) async fn standing_of_head(
        &self,
        repo: &Repo,
        head_of: (RepoId, &[u8]),
        head: &str,
    ) -> Result<Standing> {
        let pushers = self.pushers_of_head(head_of, head).await?;
        // Deploy keys and deleted accounts have no ID.
        let people: Option<Vec<UserId>> = pushers.and_then(|all| all.into_iter().collect());
        match people {
            Some(people) => self.standing(repo, people).await,
            None => Ok(Standing::External),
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

    /// What the code of a run may do now, apart from an approval: those
    /// because of whom may have left meanwhile, or somebody may have vouched
    /// for it.
    pub(crate) async fn standing_now(&self, run: RunId) -> Result<Standing> {
        let answerable = slath_db::ci_tasks::answerable(&self.pool, run).await?;
        let standing = self.standing_in(answerable).await?;
        if !standing.is_external() {
            return Ok(standing);
        }
        let vouched = slath_db::ci_vouches::of_run(&self.pool, run).await?;
        match self
            .standing_in(vouched.map(|(repo, by)| (repo, vec![by])))
            .await?
        {
            Standing::Trusted(people) => Ok(Standing::Trusted(people)),
            _ => Ok(standing),
        }
    }

    async fn standing_in(&self, answerable: Option<(RepoId, Vec<UserId>)>) -> Result<Standing> {
        let Some((repo, people)) = answerable else {
            return Ok(Standing::External);
        };
        match slath_db::repos::get(&self.pool, repo).await? {
            Some(repo) => self.standing(&repo, people).await,
            None => Ok(Standing::External),
        }
    }

    /// All of them must have write access now.
    pub(crate) async fn standing(&self, repo: &Repo, people: Vec<UserId>) -> Result<Standing> {
        let mut has_bots = false;
        for person in &people {
            let Some(user) = slath_db::users::get(&self.pool, *person).await? else {
                return Ok(Standing::External);
            };
            let subject = crate::notifications::user_subject(user.id, &user);
            let role = self.effective_role(&subject, repo).await?;
            if role.is_none_or(|role| role < Role::Write) {
                return Ok(Standing::External);
            }
            has_bots |= user.kind != UserKind::Human;
        }
        if people.is_empty() {
            return Ok(Standing::External);
        }
        if !has_bots {
            return Ok(Standing::Trusted(people));
        }
        Ok(match bot_runs(&self.pool, repo.id).await? {
            BotRuns::Always => Standing::Trusted(people),
            BotRuns::Isolated => Standing::Isolated(people),
            BotRuns::Never => Standing::External,
        })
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
