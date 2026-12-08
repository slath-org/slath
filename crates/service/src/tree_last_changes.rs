// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The last change per entry of a tree view (`git last-modified`): derived
//! data, cached by repository, commit, and directory. Computed in the
//! request within `limits.tree_last_change_timeout`; past it, by the job
//! `tree.last_changes`, while the page says it's computing.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use slath_db::jobs::LeasedJob;
use slath_db::worker::JobError;
use slath_git::ObjectId;
use slath_git::args::RepoPath;
use slath_git::browse::LastChange;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// The job that computes a directory's last changes past the request's
/// time limit.
pub const TREE_LAST_CHANGES: &str = "tree.last_changes";

/// Rows the cache keeps per repository; the oldest go first.
pub const CACHE_ROWS_PER_REPO: i64 = 2000;

/// A tree view's last changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastChanges {
    /// By entry name; entries Git didn't name aren't listed.
    Ready(Vec<LastChange>),
    /// A job computes them.
    Computing,
}

impl Services {
    /// The commit that last changed each entry of `dir` at `commit`, for
    /// a tree view of a repository the caller may read (`a`).
    pub async fn tree_last_changes(
        &self,
        a: &RepoAccess,
        commit: &ObjectId,
        dir: &RepoPath,
    ) -> Result<LastChanges> {
        if let Some(v) =
            slath_db::tree_last_changes::get(&self.pool, a.repo.id, commit.as_str(), dir.as_bytes())
                .await?
        {
            return Ok(LastChanges::Ready(
                serde_json::from_value(v).unwrap_or_default(),
            ));
        }
        let timeout = self.config.limits.tree_last_change_timeout.get();
        match self
            .compute_last_changes(a.repo.id, commit, dir, timeout)
            .await
        {
            Ok(list) => Ok(LastChanges::Ready(list)),
            Err(slath_git::GitError::Limit(slath_git::LimitKind::Timeout)) => {
                let job = slath_db::jobs::NewJob::new(
                    "default",
                    TREE_LAST_CHANGES,
                    serde_json::json!({
                        "repo_id": a.repo.id.to_string(),
                        "commit": commit.as_str(),
                        "dir": STANDARD.encode(dir.as_bytes()),
                    }),
                )
                .dedupe_key(format!(
                    "{TREE_LAST_CHANGES}:{}:{}:{}",
                    a.repo.id,
                    commit.as_str(),
                    STANDARD.encode(dir.as_bytes())
                ));
                slath_db::jobs::enqueue(&self.pool, &job).await?;
                Ok(LastChanges::Computing)
            }
            Err(e) => Err(ServiceError::internal(e)),
        }
    }

    /// Computes and caches the last changes of `dir` at `commit`.
    async fn compute_last_changes(
        &self,
        repo: slath_core::ids::RepoId,
        commit: &ObjectId,
        dir: &RepoPath,
        timeout: std::time::Duration,
    ) -> std::result::Result<Vec<LastChange>, slath_git::GitError> {
        let list = slath_git::browse::last_changes(
            &self.runner,
            &self.repo_path(repo),
            commit,
            dir,
            timeout,
        )
        .await?;
        let value = serde_json::to_value(&list).unwrap_or_default();
        if let Err(e) = slath_db::tree_last_changes::put(
            &self.pool,
            repo,
            commit.as_str(),
            dir.as_bytes(),
            &value,
        )
        .await
        {
            tracing::warn!(error = %e, "caching last changes failed");
        }
        Ok(list)
    }

    /// The `tree.last_changes` job: the same computation with the time a
    /// maintenance run gets.
    pub(crate) async fn run_tree_last_changes(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let field = |k: &str| {
            job.payload
                .get(k)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        let bad = || JobError::Permanent("payload is incomplete".to_owned());
        let repo: slath_core::ids::RepoId = field("repo_id")
            .and_then(|s| s.parse().ok())
            .ok_or_else(bad)?;
        let commit = field("commit")
            .and_then(|c| ObjectId::parse(&c).ok())
            .ok_or_else(bad)?;
        let dir = field("dir")
            .and_then(|d| STANDARD.decode(d).ok())
            .and_then(|d| RepoPath::parse(d).ok())
            .ok_or_else(bad)?;
        if slath_db::tree_last_changes::get(&self.pool, repo, commit.as_str(), dir.as_bytes())
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?
            .is_some()
        {
            return Ok(());
        }
        let timeout = self.config.limits.repo_maintenance_timeout.get();
        self.compute_last_changes(repo, &commit, &dir, timeout)
            .await
            .map(|_| ())
            .map_err(|e| JobError::Permanent(e.to_string()))
    }

    /// Keeps the cache within its rows per repository.
    pub async fn prune_tree_last_changes(&self) -> Result<u64> {
        Ok(slath_db::tree_last_changes::prune(&self.pool, CACHE_ROWS_PER_REPO).await?)
    }
}
