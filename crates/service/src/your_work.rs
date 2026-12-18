// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Your work", a signed-in person's start page: what waits on them
//! (merge requests asking for their review, their own open merge requests
//! by readiness, issues assigned to them) and the repositories they
//! starred or opened lately. Everything listed is checked against the
//! person's read access now, so losing access to a repository takes its
//! items off the page.

use std::collections::HashMap;

use slath_core::authz::{Action, Credential, Scope, Subject};
use slath_core::ids::RepoId;
use slath_db::issues::Issue;
use slath_db::merge_requests::MergeRequest;
use slath_db::repos::Repo;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::projects::ReadinessCounts;
use crate::readiness::Readiness;
use crate::repos::RepoAccess;

/// Most items of each group on the start page; the group links to its
/// full list.
pub const GROUP_ITEMS: usize = 10;
/// Most starred and recent repositories listed (start page, switcher).
pub const PLACES: usize = 8;
/// Recent visits kept per person.
const VISITS_KEPT: i64 = 20;
/// Rows read per group before checking access, so a few invisible ones
/// don't empty a group.
const ROWS_READ: i64 = 50;

/// A merge request on the start page, with its repository and readiness.
pub struct WorkMr {
    /// `namespace/name`.
    pub repo: String,
    pub mr: MergeRequest,
    /// `None` when it couldn't be computed.
    pub readiness: Option<Readiness>,
}

/// An issue on the start page, with its repository.
pub struct WorkIssue {
    /// `namespace/name`.
    pub repo: String,
    pub issue: Issue,
}

/// One group's items, the first [`GROUP_ITEMS`], how many there are in
/// all (up to the rows read), and for merge requests all of them by
/// readiness.
pub struct Group<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub readiness: ReadinessCounts,
}

impl<T> Group<T> {
    fn of(mut all: Vec<T>, readiness: ReadinessCounts) -> Self {
        let total = all.len();
        all.truncate(GROUP_ITEMS);
        Self {
            items: all,
            total,
            readiness,
        }
    }
}

/// Merge requests by the tone of their readiness.
fn counts(items: &[WorkMr]) -> ReadinessCounts {
    let mut c = ReadinessCounts::default();
    for w in items {
        match w.readiness.as_ref().map(|r| r.tone.as_str()) {
            Some("done") => c.ready += 1,
            Some("blocking") => c.blocking += 1,
            Some(_) => c.waiting += 1,
            None => c.unknown += 1,
        }
    }
    c
}

/// The start page's content.
pub struct YourWork {
    /// Open merge requests asking for the person's review.
    pub reviews: Group<WorkMr>,
    /// The person's own open merge requests, ready first, then blocked,
    /// then waiting.
    pub mine: Group<WorkMr>,
    /// Open issues assigned to the person.
    pub issues: Group<WorkIssue>,
    pub starred: Vec<Repo>,
    pub recent: Vec<Repo>,
}

/// The repositories the subject reads, looked up once each.
struct Readable<'a> {
    services: &'a Services,
    subject: &'a Subject,
    seen: HashMap<RepoId, Option<RepoAccess>>,
}

impl Readable<'_> {
    async fn get(&mut self, id: RepoId) -> Option<RepoAccess> {
        if let Some(a) = self.seen.get(&id) {
            return a.clone();
        }
        let a = self
            .services
            .repo_access_by_id(self.subject, id, Action::RepoRead)
            .await
            .ok();
        self.seen.insert(id, a.clone());
        a
    }
}

fn full_name(a: &RepoAccess) -> String {
    format!("{}/{}", a.repo.namespace, a.repo.name)
}

impl Services {
    /// Notes that a signed-in person opened a repository's page, for their
    /// recent repositories. Only browser sessions count; a failure is
    /// logged, never shown.
    pub async fn note_visit(&self, subject: &Subject, a: &RepoAccess) {
        let Subject::User {
            id,
            credential: Credential::Session,
            ..
        } = subject
        else {
            return;
        };
        if let Err(e) = slath_db::stars::visit(&self.pool, *id, a.repo.id, VISITS_KEPT).await {
            tracing::warn!(error = %e, "noting a repository visit failed");
        }
    }

    /// The repositories the subject opened lately and can still read,
    /// newest first, at most `limit`.
    pub async fn recent_repos(&self, subject: &Subject, limit: usize) -> Result<Vec<Repo>> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserRead)?;
        let rows = slath_db::repos::list_visited(&self.pool, user, VISITS_KEPT).await?;
        let mut out = Vec::new();
        for r in rows {
            if out.len() == limit {
                break;
            }
            if self
                .repo_access_by_id(subject, r.id, Action::RepoRead)
                .await
                .is_ok()
            {
                out.push(r);
            }
        }
        Ok(out)
    }

    /// A signed-in person's start page.
    pub async fn your_work(&self, subject: &Subject) -> Result<YourWork> {
        let Subject::User { id: user, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let user = *user;
        let mut readable = Readable {
            services: self,
            subject,
            seen: HashMap::new(),
        };

        let mut waiting = Vec::new();
        for w in slath_db::mr_reviews::waiting_for(&self.pool, user, ROWS_READ).await? {
            if readable.get(w.repo).await.is_some()
                && let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, w.mr).await?
            {
                waiting.push(m);
            }
        }
        let reviews = self.with_readiness(&mut readable, waiting).await?;

        let authored = slath_db::merge_requests::open_authored(&self.pool, user, ROWS_READ).await?;
        let mut mine = self.with_readiness(&mut readable, authored).await?;
        mine.sort_by_key(|w| {
            w.readiness
                .as_ref()
                .map_or(3, |r| crate::readiness::group_rank(&r.tone))
        });

        let mut issues = Vec::new();
        for i in slath_db::issues::open_assigned(&self.pool, user, ROWS_READ).await? {
            if let Some(a) = readable.get(i.repo_id).await {
                issues.push(WorkIssue {
                    repo: full_name(&a),
                    issue: i,
                });
            }
        }

        let (rc, mc) = (counts(&reviews), counts(&mine));
        let (starred, _) = self.starred_repos(subject, 0, PLACES).await?;
        let recent = self.recent_repos(subject, PLACES).await?;
        Ok(YourWork {
            reviews: Group::of(reviews, rc),
            mine: Group::of(mine, mc),
            issues: Group::of(issues, ReadinessCounts::default()),
            starred,
            recent,
        })
    }

    /// The readable ones of these merge requests with their readiness, in
    /// the same order: stored snapshots, and outdated ones computed again
    /// up to `limits.mr_list_readiness_rebuilds` in all, as a list does;
    /// the rest show as not checked yet.
    async fn with_readiness(
        &self,
        readable: &mut Readable<'_>,
        ms: Vec<MergeRequest>,
    ) -> Result<Vec<WorkMr>> {
        let mut by_repo: Vec<(RepoAccess, Vec<MergeRequest>)> = Vec::new();
        let mut order = Vec::with_capacity(ms.len());
        for m in ms {
            let Some(a) = readable.get(m.repo_id).await else {
                continue;
            };
            order.push(m.id);
            match by_repo.iter_mut().find(|(r, _)| r.repo.id == a.repo.id) {
                Some((_, list)) => list.push(m),
                None => by_repo.push((a, vec![m])),
            }
        }
        let mut budget = self.config.limits.mr_list_readiness_rebuilds;
        let mut found: HashMap<slath_core::ids::MergeRequestId, WorkMr> = HashMap::new();
        for (a, list) in by_repo {
            let readiness = self.snapshot_readiness(&a, &list, &mut budget).await?;
            for (mr, readiness) in list.into_iter().zip(readiness) {
                found.insert(
                    mr.id,
                    WorkMr {
                        repo: full_name(&a),
                        mr,
                        readiness,
                    },
                );
            }
        }
        Ok(order
            .into_iter()
            .filter_map(|id| found.remove(&id))
            .collect())
    }

    /// The top bar's counts for a signed-in person: merge requests waiting
    /// for their review and unread notifications, each at most
    /// [`COUNT_CAP`]; zero where counting failed (logged).
    pub async fn nav_counts(&self, user: slath_core::ids::UserId) -> NavCounts {
        let cap = COUNT_CAP + 1;
        let reviews = slath_db::mr_reviews::waiting_count(&self.pool, user, cap)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "counting review requests failed");
                0
            });
        let unread = slath_db::notifications::unread_count(&self.pool, user, cap)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "counting unread notifications failed");
                0
            });
        NavCounts { reviews, unread }
    }
}

/// Counts above this show as "99+".
pub const COUNT_CAP: i64 = 99;

/// The top bar's counts.
#[derive(Debug, Clone, Copy, Default)]
pub struct NavCounts {
    pub reviews: i64,
    pub unread: i64,
}

impl NavCounts {
    /// A count as the bar shows it: empty for none, "99+" above the cap.
    #[must_use]
    pub fn shown(n: i64) -> String {
        match n {
            ..=0 => String::new(),
            n if n > COUNT_CAP => format!("{COUNT_CAP}+"),
            n => n.to_string(),
        }
    }
}
