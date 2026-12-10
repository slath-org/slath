// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A work order's scoped tree: the files of a commit that its path scope
//! covers, so an agent without a checkout sees what it may work on in a
//! monorepo. The scope is the order's approved plan's paths when they
//! name some, else its own; without either, every file counts.

use slath_core::authz::{Action, Subject};
use slath_core::secret_scan::glob_match;
use slath_db::work_orders::WorkOrder;
use slath_git::ObjectId;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// The files of a commit inside an order's scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeTree {
    pub commit: String,
    /// The globs applied; empty without a scope.
    pub scope: Vec<String>,
    /// Sorted paths from the root, at most `limits.scope_tree_max_paths`.
    pub paths: Vec<String>,
    /// How many files are in the scope (and the folder).
    pub total: usize,
    /// Whether `paths` stops at the limit.
    pub cut: bool,
}

impl Services {
    /// The repository, order `number`, and the ref its tree is read at
    /// by default (the branch its instructions come from), for a reader
    /// of the repository's content.
    pub async fn work_order_tree_target(
        &self,
        subject: &Subject,
        repo: (&str, &str),
        number: i32,
    ) -> Result<(RepoAccess, WorkOrder, String)> {
        let (a, view) = self.work_order(subject, repo, number).await?;
        // The order's bot may read the order with its claim token alone;
        // that reads no repository content.
        if !a.can(subject, Action::RepoRead) {
            return Err(ServiceError::Forbidden);
        }
        let order = view.order;
        let base = match order.mr_id {
            Some(id) => {
                let id = slath_core::ids::MergeRequestId::from_uuid(id);
                match slath_db::merge_requests::get_by_id(&self.pool, id).await? {
                    Some(m) => self.trusted_branch(&a, &m.target_branch).await?,
                    None => a.repo.default_branch.clone(),
                }
            }
            None => a.repo.default_branch.clone(),
        };
        Ok((a, order, base))
    }

    /// The files of `commit` inside `order`'s scope, under `folder` when
    /// given (404 when no file is under it). The caller has checked that
    /// the subject may read `commit`.
    pub async fn scope_tree(
        &self,
        a: &RepoAccess,
        order: &WorkOrder,
        commit: &ObjectId,
        folder: Option<&str>,
    ) -> Result<ScopeTree> {
        let scope = self
            .order_paths(order)
            .await?
            .map(|(p, _)| p)
            .unwrap_or_default();
        let files = slath_git::browse::tree_files(&self.runner, &self.repo_path(a.repo.id), commit)
            .await
            .map_err(ServiceError::internal)?;
        let prefix = folder.filter(|f| !f.is_empty()).map(|f| format!("{f}/"));
        let mut in_folder = false;
        let mut paths: Vec<String> = Vec::new();
        for f in files {
            if let Some(p) = &prefix {
                if !f.path.starts_with(p.as_bytes()) {
                    continue;
                }
                in_folder = true;
            }
            if scope.is_empty() || scope.iter().any(|g| glob_match(g.as_bytes(), &f.path)) {
                paths.push(String::from_utf8_lossy(&f.path).into_owned());
            }
        }
        if prefix.is_some() && !in_folder {
            return Err(ServiceError::NotFound);
        }
        paths.sort();
        let total = paths.len();
        let max = self.config.limits.scope_tree_max_paths;
        paths.truncate(max);
        Ok(ScopeTree {
            commit: commit.as_str().to_owned(),
            scope,
            paths,
            total,
            cut: total > max,
        })
    }
}
