// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Conditional required checks: which of a merge request's required
//! contexts apply to what would land. A context limited to projects, path
//! classes, or globs is required only when a changed path of the landing
//! diff, or of a change version's own diff in it, touches them, as the
//! default branch defines them. Nothing is stored: the same trees give the
//! same answer, whoever made them.

use slath_core::check_scope::Decision;
use slath_db::merge_requests::MergeRequest;
use slath_db::repos::Repo;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::mr_reviews::{Requirement, met};
use crate::protections::Effective;

impl Services {
    /// The paths `lands` (`m`, or a prefix's top) changes with the first
    /// `upto` changes: those of its whole diff and of each change
    /// version's own diff, renames by both paths.
    async fn landing_paths(
        &self,
        m: &MergeRequest,
        lands: &MergeRequest,
        upto: Option<usize>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut paths = self.mr_changed_paths(lands).await?;
        let dir = self.repo_path(m.repo_id);
        for u in self.landing_units(m, lands, upto).await? {
            paths.extend(
                slath_git::browse::changed_paths(&self.runner, &dir, u.base.as_ref(), &u.head)
                    .await
                    .map_err(ServiceError::internal)?,
            );
        }
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }

    /// Leaves out of `eff` the required checks that don't apply to what
    /// would land, and returns a met `statuses` row for each, saying why,
    /// in the tone `skipped`.
    /// A check required only because a name of its entry isn't in effect
    /// keeps that reason for its row. Without a head, nothing changes.
    pub(crate) async fn scope_checks(
        &self,
        repo: &Repo,
        (m, lands, upto): (&MergeRequest, &MergeRequest, Option<usize>),
        eff: &mut Effective,
    ) -> Result<Vec<Requirement>> {
        let mut out = Vec::new();
        if lands.head_oid.is_none() || eff.required_checks.iter().all(|c| c.applies_to.is_none()) {
            return Ok(out);
        }
        let paths = self.landing_paths(m, lands, upto).await?;
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let projects = self.projects_at(repo.id, &repo.default_branch).await?;
        let mut kept = Vec::new();
        for mut c in std::mem::take(&mut eff.required_checks) {
            let decision = match &c.applies_to {
                None => Decision::Required(None),
                Some(a) => a.decide(
                    paths.iter().map(Vec::as_slice),
                    &classes,
                    &projects.projects,
                ),
            };
            match decision {
                Decision::Required(why) => {
                    c.why = why;
                    kept.push(c);
                }
                Decision::NotRequired(reason) => {
                    let mut r = met("statuses", format!("{}: {reason}.", c.context));
                    r.tone = "skipped";
                    out.push(r);
                }
            }
        }
        eff.required_checks = kept;
        Ok(out)
    }

    /// [`Self::scope_checks`] for the whole merge request, reading its
    /// repository.
    pub(crate) async fn scope_checks_of(
        &self,
        m: &MergeRequest,
        eff: &mut Effective,
    ) -> Result<Vec<Requirement>> {
        let Some(repo) = slath_db::repos::get(&self.pool, m.repo_id).await? else {
            return Ok(Vec::new());
        };
        self.scope_checks(&repo, (m, m, None), eff).await
    }
}
