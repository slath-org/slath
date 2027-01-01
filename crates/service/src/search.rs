// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Search over issues and merge requests (with their comments) and over
//! repositories.
//!
//! What the subject may read is part of the database query, before ranking
//! and paging, so a private match is never counted, ranked, or returned,
//! and pages stay full.

use slath_core::authz::{Action, Credential, Scope, Subject, UserState};
use slath_db::search::{ItemHit, RepoHit, Viewer};

use crate::Services;
use crate::error::Result;

/// What to search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Items {
    Issues,
    MergeRequests,
}

/// Longest query in characters.
const MAX_QUERY: usize = 200;

/// What of all repositories the subject can see, for queries that filter by it.
pub(crate) fn viewer(subject: &Subject) -> Viewer {
    match subject {
        Subject::User {
            id,
            state: UserState::Active,
            is_site_admin,
            credential,
            ..
        } => match credential {
            // Without `repo:read`, a token searches what anonymous visitors see.
            Credential::Token { scopes, .. }
                if !scopes.iter().any(|s| s.implies(Scope::RepoRead)) =>
            {
                Viewer::default()
            }
            Credential::Token {
                repo_ids: Some(ids),
                ..
            } => Viewer {
                user: Some(*id),
                site_admin: false,
                only: Some(ids.clone()),
            },
            Credential::Task { repo_id, .. } => Viewer {
                user: Some(*id),
                site_admin: false,
                only: Some(vec![*repo_id]),
            },
            _ => Viewer {
                user: Some(*id),
                site_admin: *is_site_admin,
                only: None,
            },
        },
        _ => Viewer::default(),
    }
}

/// The repository of a task token: nothing else exists for it.
fn task_repo(subject: &Subject) -> Option<slath_core::ids::RepoId> {
    match subject {
        Subject::User {
            credential: Credential::Task { repo_id, .. },
            ..
        } => Some(*repo_id),
        _ => None,
    }
}

fn clean(q: &str) -> String {
    q.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_QUERY)
        .collect()
}

/// Phones and word processors turn the quotes around a phrase into curly ones,
/// which PostgreSQL would ignore.
fn plain_quotes(q: &str) -> String {
    q.replace(['“', '”', '„', '«', '»'], "\"")
}

impl Services {
    /// Issues or merge requests matching `q` that the subject can read, best
    /// first. With `repo`, only that repository (which must be readable).
    pub async fn search_items(
        &self,
        subject: &Subject,
        what: Items,
        q: &str,
        repo: Option<(&str, &str)>,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ItemHit>> {
        let q = plain_quotes(&clean(q));
        let repo_id = match repo {
            Some((ns, name)) => Some(
                self.repo_access(subject, ns, name, Action::RepoRead)
                    .await?
                    .repo
                    .id,
            ),
            // A task token searches its own repository only.
            None => task_repo(subject),
        };
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let (by, pool) = (viewer(subject), &self.pool);
        let (offset, limit) = (offset.max(0), limit.clamp(1, 201));
        Ok(match what {
            Items::Issues => {
                slath_db::search::issues(pool, &by, &q, repo_id, offset, limit).await?
            }
            Items::MergeRequests => {
                slath_db::search::merge_requests(pool, &by, &q, repo_id, offset, limit).await?
            }
        })
    }

    /// Repositories whose name or description contains `q`.
    pub async fn search_repos(
        &self,
        subject: &Subject,
        q: &str,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<RepoHit>> {
        let q = clean(q);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(id) = task_repo(subject) {
            let Some(own) = slath_db::repos::get(&self.pool, id).await? else {
                return Ok(Vec::new());
            };
            let mut hits =
                slath_db::search::repos(&self.pool, &viewer(subject), &q, 0, 201).await?;
            hits.retain(|h| h.namespace == own.namespace && h.name == own.name);
            return Ok(hits
                .into_iter()
                .skip(usize::try_from(offset.max(0)).unwrap_or(0))
                .collect());
        }
        Ok(slath_db::search::repos(
            &self.pool,
            &viewer(subject),
            &q,
            offset.max(0),
            limit.clamp(1, 201),
        )
        .await?)
    }
}
