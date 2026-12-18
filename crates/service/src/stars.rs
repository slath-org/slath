// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stars: repositories a person marks to find them again, in the side
//! menu's switcher and on their start page. A star is private to the
//! person: nobody else sees it, and there's no count. Starring needs read
//! access; a repository the person can no longer read stays starred but
//! isn't listed, so a star never reveals what became invisible.

use slath_core::authz::{Action, Scope, Subject};
use slath_db::repos::Repo;

use crate::Services;
use crate::error::Result;
use crate::repos::RepoAccess;

impl Services {
    /// Stars (`starred`) or unstars a repository the subject can read
    /// (404 otherwise, also for unstarring). Tokens need `user:write`.
    pub async fn set_star(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        starred: bool,
    ) -> Result<()> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserWrite)?;
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        slath_db::stars::set(&self.pool, user, a.repo.id, starred).await?;
        Ok(())
    }

    /// Whether the subject starred the repository; `None` without an
    /// account (or for a credential that can't read the person's stars).
    pub async fn starred(&self, subject: &Subject, a: &RepoAccess) -> Option<bool> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserRead).ok()?;
        match slath_db::stars::is_starred(&self.pool, user, a.repo.id).await {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!(error = %e, "looking up a star failed");
                None
            }
        }
    }

    /// The subject's starred repositories they can still read, newest star
    /// first, from the `limit` stars after `offset`, and whether more
    /// follow. Tokens need `user:read`. A page may hold fewer than `limit`
    /// where repositories became invisible.
    pub async fn starred_repos(
        &self,
        subject: &Subject,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<Repo>, bool)> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserRead)?;
        let mut rows = slath_db::repos::list_starred(
            &self.pool,
            user,
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX),
        )
        .await?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            if self
                .repo_access_by_id(subject, r.id, Action::RepoRead)
                .await
                .is_ok()
            {
                out.push(r);
            }
        }
        Ok((out, more))
    }
}
