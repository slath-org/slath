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
use crate::error::Result;
use crate::projects::ReadinessCounts;
use crate::readiness::Readiness;
use crate::repos::RepoAccess;
pub use slath_db::your_work::Role;

/// Most items of each group on the start page; the group links to its
/// full list.
pub const GROUP_ITEMS: usize = 10;
/// Most starred and recent repositories listed (start page, switcher).
pub const PLACES: usize = 8;
/// Recent visits kept per person.
const VISITS_KEPT: i64 = 20;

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
/// all, and for merge requests all of them by readiness.
pub struct Group<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub readiness: ReadinessCounts,
}

/// A page of one of the person's merge request lists.
pub struct MrPage {
    pub items: Vec<WorkMr>,
    /// All of the list by readiness, not only this page.
    pub readiness: ReadinessCounts,
    pub total: i64,
    /// More items follow this page.
    pub more: bool,
}

impl MrPage {
    fn into_group(self) -> Group<WorkMr> {
        Group {
            total: usize::try_from(self.total).unwrap_or(0),
            items: self.items,
            readiness: self.readiness,
        }
    }
}

/// A page of the issues assigned to the person.
pub struct IssuePage {
    pub items: Vec<WorkIssue>,
    pub total: i64,
    pub more: bool,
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

    /// A signed-in person's start page: the first items of each list,
    /// with their totals.
    pub async fn your_work(&self, subject: &Subject) -> Result<YourWork> {
        let reviews = self
            .work_mrs(subject, Role::Reviewer, 0, GROUP_ITEMS)
            .await?;
        let mine = self.work_mrs(subject, Role::Author, 0, GROUP_ITEMS).await?;
        let issues = self.work_issues(subject, 0, GROUP_ITEMS).await?;
        let (starred, _) = self.starred_repos(subject, 0, PLACES).await?;
        let recent = self.recent_repos(subject, PLACES).await?;
        Ok(YourWork {
            reviews: reviews.into_group(),
            mine: mine.into_group(),
            issues: Group {
                total: usize::try_from(issues.total).unwrap_or(0),
                items: issues.items,
                readiness: ReadinessCounts::default(),
            },
            starred,
            recent,
        })
    }

    /// A page of the subject's open merge requests in a role (written by
    /// them, or asking for their review), in repositories they read: ready
    /// first, then blocking, waiting, and not computed yet, each most
    /// recently updated first. Outdated readiness is computed again first,
    /// up to `limits.mr_list_readiness_rebuilds`, as a list does. Tokens
    /// need `user:read` (and `repo:read` for private repositories).
    pub async fn work_mrs(
        &self,
        subject: &Subject,
        role: Role,
        offset: usize,
        limit: usize,
    ) -> Result<MrPage> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserRead)?;
        let mut readable = Readable {
            services: self,
            subject,
            seen: HashMap::new(),
        };
        // Outdated snapshots first, so the order and the counts are current.
        let mut budget = self.config.limits.mr_list_readiness_rebuilds;
        let outdated = slath_db::your_work::outdated_mrs(
            &self.pool,
            user,
            role,
            i64::try_from(budget).unwrap_or(i64::MAX),
        )
        .await?;
        let mut stale = Vec::new();
        for (id, _) in outdated {
            if let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? {
                stale.push(m);
            }
        }
        self.with_readiness(&mut readable, stale, &mut budget)
            .await?;

        let rows = slath_db::your_work::mrs(
            &self.pool,
            user,
            role,
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX),
        )
        .await?;
        let more = rows.len() > limit;
        let rows: Vec<MergeRequest> = rows.into_iter().take(limit).collect();
        let items = self.with_readiness(&mut readable, rows, &mut 0).await?;
        let c = slath_db::your_work::mr_counts(&self.pool, user, role).await?;
        Ok(MrPage {
            items,
            readiness: ReadinessCounts {
                ready: c.ready,
                blocking: c.blocking,
                waiting: c.waiting,
                unknown: c.unknown,
            },
            total: c.total(),
            more,
        })
    }

    /// A page of the open issues assigned to the subject, in repositories
    /// with issues they read, most recently updated first.
    pub async fn work_issues(
        &self,
        subject: &Subject,
        offset: usize,
        limit: usize,
    ) -> Result<IssuePage> {
        let user = crate::tokens::user_with_scope(subject, Scope::UserRead)?;
        let mut readable = Readable {
            services: self,
            subject,
            seen: HashMap::new(),
        };
        let rows = slath_db::your_work::assigned(
            &self.pool,
            user,
            i64::try_from(offset).unwrap_or(i64::MAX),
            i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX),
        )
        .await?;
        let more = rows.len() > limit;
        let mut items = Vec::new();
        for i in rows.into_iter().take(limit) {
            if let Some(a) = readable.get(i.repo_id).await {
                items.push(WorkIssue {
                    repo: full_name(&a),
                    issue: i,
                });
            }
        }
        let total = slath_db::your_work::assigned_count(&self.pool, user).await?;
        Ok(IssuePage { items, total, more })
    }

    /// The readable ones of these merge requests with their readiness, in
    /// the same order: stored snapshots, and outdated ones computed again
    /// up to `limits.mr_list_readiness_rebuilds` in all, as a list does;
    /// the rest show as not checked yet.
    async fn with_readiness(
        &self,
        readable: &mut Readable<'_>,
        ms: Vec<MergeRequest>,
        budget: &mut usize,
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
        let mut found: HashMap<slath_core::ids::MergeRequestId, WorkMr> = HashMap::new();
        for (a, list) in by_repo {
            let readiness = self.snapshot_readiness(&a, &list, budget).await?;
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
