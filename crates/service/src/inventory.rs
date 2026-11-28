// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Diff inventories (D-54 item 1) for merge request revisions, change
//! versions, and commits: every file in exactly one class, with the limits
//! named and the files left out counted. The same function serves the API
//! and the diff views, so they agree.

use slath_core::authz::Subject;
use slath_core::ids::RepoId;
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::inventory::Inventory;

use crate::Services;
use crate::error::{Result, ServiceError};

/// The largest raw diff read for an inventory (as for the diff views).
const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;

impl Services {
    /// The diff `base..head` in `repo` as the diff views parse it (within
    /// the diff limits), and whether the raw diff was cut.
    pub(crate) async fn parsed_diff(
        &self,
        repo: RepoId,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<(slath_git::diff::Diff, Vec<u8>, bool)> {
        let dir = self.repo_path(repo);
        let (raw, cut) = slath_git::browse::diff(
            &self.runner,
            &dir,
            base,
            head,
            slath_git::browse::DiffOptions::default(),
            MAX_DIFF_BYTES,
        )
        .await
        .map_err(ServiceError::internal)?;
        let limits = &self.config.limits;
        let diff = slath_git::diff::parse(&raw, limits.diff_max_files, limits.diff_max_lines);
        Ok((diff, raw, cut))
    }

    /// The inventory of `base..head` in `repo` (from the empty tree without
    /// a base); generated files are read from `head`'s `.gitattributes`.
    pub async fn diff_inventory(
        &self,
        repo: RepoId,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<Inventory> {
        Ok(self.diff_with_inventory(repo, base, head).await?.1)
    }

    /// The parsed diff `base..head` and its inventory (its files in the
    /// diff's order).
    pub(crate) async fn diff_with_inventory(
        &self,
        repo: RepoId,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<(slath_git::diff::Diff, Inventory)> {
        let dir = self.repo_path(repo);
        let limits = &self.config.limits;
        let (diff, raw, cut) = self.parsed_diff(repo, base, head).await?;
        let total = if cut {
            slath_git::browse::changed_file_count(&self.runner, &dir, base, head)
                .await
                .map_err(ServiceError::internal)?
        } else {
            raw.split(|&b| b == b'\n')
                .filter(|l| l.starts_with(b"diff --git "))
                .count()
        };
        let paths: Vec<Vec<u8>> = diff.files.iter().map(|f| f.path().to_vec()).collect();
        let generated = slath_git::browse::generated_paths(&self.runner, &dir, head, &paths)
            .await
            .unwrap_or_default();
        let inventory =
            slath_git::inventory::inventory(&diff, total, limits.diff_max_files, &generated);
        Ok((diff, inventory))
    }

    /// The inventory of a merge request's revision `revision` (default:
    /// the current one), or of the change version `commit` in it.
    pub async fn mr_inventory(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        revision: Option<i32>,
        commit: Option<&str>,
    ) -> Result<Inventory> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let (base, head) = self.mr_diff_range(&m, revision, commit).await?;
        let mut inv = self.diff_inventory(a.repo.id, base.as_ref(), &head).await?;
        // A merge request's review leaves out what folding classes fold.
        let folds = self.folds_by_class(a.repo.id).await?;
        inv.fold_by_rule(|p| folds.reason(p));
        Ok(inv)
    }

    /// The range of revision `revision` of `m` (default: the current one):
    /// its merge base and head, or the change version `commit`'s parent
    /// and commit in it. 404 for a revision or version it doesn't have.
    pub(crate) async fn mr_diff_range(
        &self,
        m: &MergeRequest,
        revision: Option<i32>,
        commit: Option<&str>,
    ) -> Result<(Option<ObjectId>, ObjectId)> {
        let seq = revision.unwrap_or(m.revisions);
        let revs = slath_db::merge_requests::revisions(&self.pool, m.id).await?;
        let r = revs
            .iter()
            .find(|r| r.seq == seq)
            .ok_or(ServiceError::NotFound)?;
        let parse = |s: &str| ObjectId::parse(s).map_err(ServiceError::internal);
        Ok(match commit {
            Some(c) => {
                let v = slath_db::mr_changes::versions(&self.pool, m.id)
                    .await?
                    .into_iter()
                    .find(|v| v.revision_seq == seq && v.commit_oid == c)
                    .ok_or(ServiceError::NotFound)?;
                (
                    v.parent_oid.as_deref().map(parse).transpose()?,
                    parse(&v.commit_oid)?,
                )
            }
            None => (
                r.merge_base_oid.as_deref().map(parse).transpose()?,
                parse(&r.head_oid)?,
            ),
        })
    }
}
