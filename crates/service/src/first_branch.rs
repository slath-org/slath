// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The default branch of a repository that gets its first push.
//!
//! A new repository has a default branch before it has any branch. Somebody
//! who pushes a project with another name for it, such as `master`, would
//! otherwise end up with a default branch that doesn't exist: merge requests
//! would have no target, and files that count only on the default branch
//! would count nowhere.

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_git::args::RefName;
use slath_git::browse::{self, RefKind};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// Names that most projects use for it, and which one wins.
const USUAL: [&str; 2] = ["main", "master"];

/// What a push leaves the default branch like.
pub(crate) enum DefaultBranch {
    Exists,
    /// It didn't exist, and now it's this pushed one.
    Now(String),
    /// There's no branch with its name, which is this.
    Missing(String),
}

impl Services {
    /// Makes a pushed branch the default one if the repository's default
    /// branch doesn't exist: its only branch, or the one with a usual name.
    /// Only for those who may change the setting.
    pub(crate) async fn adopt_default_branch(
        &self,
        subject: &Subject,
        repo: RepoId,
    ) -> Result<DefaultBranch> {
        // Every push comes here, so the snapshot answers first. It doesn't
        // know this push yet.
        if slath_db::refs::has_default_branch(&self.pool, repo).await? {
            return Ok(DefaultBranch::Exists);
        }
        let Some(r) = slath_db::repos::get(&self.pool, repo).await? else {
            return Ok(DefaultBranch::Exists);
        };
        if self.has_branch(repo, &r.default_branch).await? {
            return Ok(DefaultBranch::Exists);
        }
        let access = match self
            .repo_access_by_id(subject, repo, Action::RepoSettings)
            .await
        {
            Ok(a) => a,
            Err(ServiceError::Forbidden | ServiceError::NotFound) => {
                return Ok(DefaultBranch::Missing(r.default_branch));
            }
            Err(e) => return Err(e),
        };
        let Some(new) = self.likely_default(&access).await? else {
            return Ok(DefaultBranch::Missing(r.default_branch));
        };
        let head = format!("refs/heads/{new}");
        slath_git::storage::set_head(&self.runner, &self.repo_path(repo), &head)
            .await
            .map_err(ServiceError::internal)?;
        slath_db::repos::set_default_branch(&self.pool, repo, &new).await?;
        self.queue_schedules(repo).await?;
        Ok(DefaultBranch::Now(new))
    }

    /// Whether the repository has a branch with this name.
    pub(crate) async fn has_branch(&self, repo: RepoId, name: &str) -> Result<bool> {
        match RefName::branch(name.as_bytes()) {
            Ok(r) => Ok(self.branch_head(repo, &r).await?.is_some()),
            Err(_) => Ok(false),
        }
    }

    async fn likely_default(&self, a: &RepoAccess) -> Result<Option<String>> {
        let id = a.repo.id;
        for name in USUAL {
            if self.has_branch(id, name).await? {
                return Ok(Some(name.to_owned()));
            }
        }
        // Branches that only carry one change each don't count.
        let prefix = &a.repo.change_source_prefix;
        let dir = self.repo_path(id);
        let all = browse::list_refs(&self.runner, &dir, RefKind::Branch, 2, prefix)
            .await
            .map_err(ServiceError::internal)?;
        // Two are enough to see that it isn't the only one.
        Ok(match all.as_slice() {
            [only] => String::from_utf8(only.name.clone()).ok(),
            _ => None,
        })
    }
}
