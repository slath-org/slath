// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review after landing: what a lower review tier, the accountable person's
//! review, or the one-maintainer policy let land stays on a list until
//! somebody else has looked at it. It never holds anything up.

use slath_core::authz::{Action, Subject};
use slath_db::merge_requests::MergeRequest;
use slath_db::mr_landings::{self as db, Landing};

use crate::Services;
use crate::error::Result;

impl Services {
    /// What of `m` landed with less than the full review.
    pub async fn landings(&self, m: &MergeRequest) -> Result<Vec<Landing>> {
        let of = db::Filter {
            repo: m.repo_id,
            mrs: Some(&[m.id]),
            is_reviewed: None,
        };
        Ok(db::list(&self.pool, of, (0, i64::MAX)).await?)
    }

    /// A page of a repository's, those that landed first first, and whether
    /// there are more.
    pub async fn repo_landings(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        is_reviewed: Option<bool>,
        (offset, limit): (usize, usize),
    ) -> Result<(Vec<Landing>, bool)> {
        let a = self.mrs_access(subject, ns, repo, Action::RepoRead).await?;
        let of = db::Filter {
            repo: a.repo.id,
            mrs: None,
            is_reviewed,
        };
        let number = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let page = (number(offset), number(limit.saturating_add(1)));
        let mut found = db::list(&self.pool, of, page).await?;
        let has_more = found.len() > limit;
        found.truncate(limit);
        Ok((found, has_more))
    }
}
