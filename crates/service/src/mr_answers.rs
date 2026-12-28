// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an answer says about merge requests beyond their own rows. The
//! merge requests of a list mostly share their repository, their authors,
//! and their branch, so each of those is looked up once for a whole answer.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use slath_core::authz::{Action, UserKind, UserState};
use slath_core::ids::{RepoId, UserId};
use slath_db::merge_requests::{AutoMerge, MergeRequest};
use slath_db::repos::Repo;
use slath_db::users::User;
use uuid::Uuid;

use crate::Services;
use crate::accountable::Accountable;
use crate::change_sources::is_source;
use crate::error::{Result, ServiceError};
use crate::merge_queue::Queued;
use crate::source_consent::SourceWaits;

/// What an answer says about a merge request beyond its row.
#[derive(Debug, Clone)]
pub struct Details {
    /// `ns/name` of the repository that it comes from, while that exists.
    pub source_name: Option<String>,
    /// Whether it comes from one of its repository's change sources.
    pub is_change_source: bool,
    pub source_waits: Option<SourceWaits>,
    pub auto_merge: Option<AutoMerge>,
    pub queued: Option<Queued>,
    pub accountable: Accountable,
}

/// What was looked up for an answer so far.
#[derive(Default)]
pub(crate) struct Seen {
    repos: HashMap<RepoId, Option<Repo>>,
    users: HashMap<UserId, Option<User>>,
    able: HashMap<(UserId, RepoId, Action), bool>,
}

impl Services {
    pub(crate) async fn seen_repo<'s>(
        &self,
        seen: &'s mut Seen,
        id: RepoId,
    ) -> Result<Option<&'s Repo>> {
        let repo = match seen.repos.entry(id) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => new.insert(slath_db::repos::get(&self.pool, id).await?),
        };
        Ok(repo.as_ref())
    }

    pub(crate) async fn seen_user<'s>(
        &self,
        seen: &'s mut Seen,
        id: UserId,
    ) -> Result<Option<&'s User>> {
        let user = match seen.users.entry(id) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => new.insert(slath_db::users::get(&self.pool, id).await?),
        };
        Ok(user.as_ref())
    }

    /// A person's name while they may still do `action` in `repo`, so
    /// someone who left or lost the access it takes answers for nothing.
    pub(crate) async fn able_person(
        &self,
        seen: &mut Seen,
        id: UserId,
        repo: RepoId,
        action: Action,
    ) -> Result<Option<String>> {
        let Some(u) = self.seen_user(seen, id).await?.cloned() else {
            return Ok(None);
        };
        if u.kind != UserKind::Human || u.state == UserState::Deleted {
            return Ok(None);
        }
        let able = match seen.able.get(&(id, repo, action)) {
            Some(able) => *able,
            None => {
                let s = crate::notifications::user_subject(id, &u);
                let able = match self.repo_access_by_id(&s, repo, action).await {
                    Ok(a) => a.can(&s, action),
                    Err(
                        ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked,
                    ) => false,
                    Err(e) => return Err(e),
                };
                seen.able.insert((id, repo, action), able);
                able
            }
        };
        Ok(able.then_some(u.name))
    }

    /// The details of merge requests, in their order, for whoever may read
    /// them.
    pub async fn mr_answers(&self, mrs: &[MergeRequest]) -> Result<Vec<Details>> {
        let ids: Vec<Uuid> = mrs.iter().map(|m| *m.id.as_uuid()).collect();
        let auto_merges = slath_db::merge_requests::auto_merges_of(&self.pool, &ids).await?;
        let mut auto_merges: HashMap<_, _> = auto_merges.into_iter().collect();
        let mut queued = self.queued_of(&ids).await?;
        let mut seen = Seen::default();
        let mut details = Vec::with_capacity(mrs.len());
        for m in mrs {
            let source_name = match m.source_repo_id {
                Some(id) => self.seen_repo(&mut seen, id).await?,
                None => None,
            };
            let source_name = source_name.map(|r| format!("{}/{}", r.namespace, r.name));
            let repo = self.seen_repo(&mut seen, m.repo_id).await?;
            let prefix = &repo.ok_or(ServiceError::NotFound)?.change_source_prefix;
            let is_fork = m.source_repo_id.is_some_and(|s| s != m.repo_id);
            details.push(Details {
                source_name,
                is_change_source: !is_fork && is_source(prefix, &m.source_branch()),
                source_waits: self.source_waits_in(&mut seen, m).await?,
                auto_merge: auto_merges.remove(m.id.as_uuid()),
                queued: queued.remove(m.id.as_uuid()),
                accountable: self.accountable_in(&mut seen, m).await?,
            });
        }
        Ok(details)
    }
}
