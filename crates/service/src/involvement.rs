// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI involvement in a merge request, as two kinds of data that never mix.
//! Observed: the commits a bot brought (under a work order's task token, or
//! written by Slath for the bot), recorded when they arrived, and the
//! context records bound to it. Claimed: what commit trailers say. Both are
//! keyed by commit, so Git-made, jj-made, and mixed stacks give the same
//! results. Nothing here fetches a link a trailer names.

use slath_core::authz::Subject;
use slath_core::ids::RepoId;
use slath_git::ObjectId;

use crate::Services;
use crate::error::{Result, ServiceError};

/// A commit of the range that a bot brought.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ObservedCommit {
    pub commit: String,
    pub bot: String,
    /// The work order whose task token pushed it.
    pub order: Option<i32>,
    /// Slath wrote it for the bot.
    pub written_by_slath: bool,
}

/// What Slath saw.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Observed {
    /// Only commits with something observed, oldest first.
    pub commits: Vec<ObservedCommit>,
    /// Context records bound to it that the viewer can see.
    pub context_records: usize,
}

/// A trailer of a commit of the range that says an agent took part.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrailerClaim {
    pub commit: String,
    pub key: &'static str,
    pub value: String,
    pub agent: Option<&'static str>,
    /// Shown as a link to another site; never fetched.
    pub url: Option<String>,
}

/// What people and tools say.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Claimed {
    pub trailers: Vec<TrailerClaim>,
}

/// A merge request's (or one change version's) AI involvement.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Involvement {
    pub observed: Observed,
    pub claimed: Claimed,
    /// What couldn't be read exactly, in words.
    pub incomplete: Vec<String>,
    /// The commits of the range read, for "3 of 3 commits".
    #[serde(skip)]
    pub commits_total: usize,
}

impl Involvement {
    /// Whether anything is observed or claimed.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.observed.commits.is_empty()
            || self.observed.context_records > 0
            || !self.claimed.trailers.is_empty()
    }
}

/// What the commits of a range say about involvement.
struct RangeInvolvement {
    commits: Vec<ObservedCommit>,
    trailers: Vec<TrailerClaim>,
    total: usize,
    incomplete: Vec<String>,
}

impl Services {
    /// The commits of `base..head` in `repo` (at most
    /// `limits.review_max_commits`, the newest) that a bot brought, and
    /// their trailers that say an agent took part.
    async fn range_involvement(
        &self,
        repo: RepoId,
        dir: &std::path::Path,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<RangeInvolvement> {
        let max = self.config.limits.review_max_commits;
        let mut messages =
            slath_git::browse::messages_range(&self.runner, dir, base, head, max + 1)
                .await
                .map_err(ServiceError::internal)?;
        let mut incomplete = Vec::new();
        if messages.len() > max {
            // Oldest first: keep the newest `max`.
            messages.drain(..messages.len() - max);
            incomplete.push(format!(
                "More than {max} commits: only the newest {max} were checked."
            ));
        }
        let oids: Vec<String> = messages
            .iter()
            .map(|(o, _)| o.as_str().to_owned())
            .collect();
        let arrivals = slath_db::bot_commits::arrivals(&self.pool, repo, &oids).await?;
        let commits = oids
            .iter()
            .filter_map(|o| arrivals.iter().find(|a| &a.oid == o))
            .map(|a| ObservedCommit {
                commit: a.oid.clone(),
                bot: a.bot.clone(),
                order: a.order,
                written_by_slath: a.written_by_slath,
            })
            .collect();
        let trailers = messages
            .iter()
            .flat_map(|(oid, msg)| {
                slath_core::involvement::trailers(msg)
                    .into_iter()
                    .map(|t| TrailerClaim {
                        commit: oid.as_str().to_owned(),
                        key: t.key,
                        value: t.value,
                        agent: t.agent,
                        url: t.url,
                    })
            })
            .collect();
        Ok(RangeInvolvement {
            commits,
            trailers,
            total: oids.len(),
            incomplete,
        })
    }

    /// For a new revision's list filters: how many commits of `base..head`
    /// a bot brought, and how many carry trailers that say an agent took
    /// part.
    pub(crate) async fn involvement_counts(
        &self,
        repo: RepoId,
        dir: &std::path::Path,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<(i32, i32)> {
        let r = self.range_involvement(repo, dir, base, head).await?;
        let mut claimed: Vec<&str> = r.trailers.iter().map(|t| t.commit.as_str()).collect();
        claimed.dedup();
        let n = |x: usize| i32::try_from(x).unwrap_or(i32::MAX);
        Ok((n(r.commits.len()), n(claimed.len())))
    }

    /// The AI involvement of a merge request's current revision, or of its
    /// change version `commit` there. Readers of the merge request see it;
    /// context records count only where the viewer sees them.
    pub async fn mr_involvement(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        commit: Option<&str>,
    ) -> Result<Involvement> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        if m.revisions == 0 {
            return Ok(Involvement::default());
        }
        let (base, head) = self.mr_diff_range(&m, None, commit).await?;
        let dir = self.repo_path(m.repo_id);
        let r = self
            .range_involvement(m.repo_id, &dir, base.as_ref(), &head)
            .await?;
        let change = match commit {
            Some(c) => slath_db::mr_changes::versions(&self.pool, m.id)
                .await?
                .into_iter()
                .find(|v| v.revision_seq == m.revisions && v.commit_oid == c)
                .and_then(|v| v.change_id),
            None => None,
        };
        // A version without a resolved change has no records of its own.
        let records = if commit.is_some() && change.is_none() {
            Vec::new()
        } else {
            self.context_records(
                subject,
                &a,
                slath_db::context_records::Filter {
                    mr: Some(m.id),
                    change,
                    ..Default::default()
                },
                200,
            )
            .await?
        };
        Ok(Involvement {
            observed: Observed {
                commits: r.commits,
                context_records: records
                    .iter()
                    .filter(|x| x.record.deleted.is_none())
                    .count(),
            },
            claimed: Claimed {
                trailers: r.trailers,
            },
            incomplete: r.incomplete,
            commits_total: r.total,
        })
    }
}
