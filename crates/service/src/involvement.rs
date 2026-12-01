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

/// A merge request's disclosure: its author's claim of how much AI did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Disclosure {
    pub code: String,
    pub tests: String,
    pub docs: String,
    pub review: String,
    pub tools: Option<String>,
    /// Who gave it; `None` once their account is gone.
    pub author: Option<String>,
    pub origin: String,
    #[serde(skip)]
    pub at: time::OffsetDateTime,
}

impl Disclosure {
    /// The areas with their levels, in [`slath_core::involvement::AREAS`]
    /// order.
    #[must_use]
    pub fn levels(&self) -> [(&'static str, &str); 4] {
        let [code, tests, docs, review] = slath_core::involvement::AREAS;
        [
            (code, self.code.as_str()),
            (tests, self.tests.as_str()),
            (docs, self.docs.as_str()),
            (review, self.review.as_str()),
        ]
    }

    /// Whether it says AI took part anywhere.
    #[must_use]
    pub fn claims_any(&self) -> bool {
        self.levels().iter().any(|(_, l)| *l != "none")
    }
}

impl From<slath_db::ai_disclosures::Disclosure> for Disclosure {
    fn from(d: slath_db::ai_disclosures::Disclosure) -> Self {
        Self {
            code: d.code,
            tests: d.tests,
            docs: d.docs,
            review: d.review,
            tools: d.tools,
            author: d.author,
            origin: d.origin,
            at: d.updated_at,
        }
    }
}

/// A disclosure as someone gives it: each area's level, and the tools.
#[derive(Debug, Clone, Default)]
pub struct DisclosureInput {
    pub code: String,
    pub tests: String,
    pub docs: String,
    pub review: String,
    pub tools: Option<String>,
}

/// The repository settings for the disclosure: `optional`, `outside`
/// (outside contributors), `everyone`.
pub const DISCLOSURE_SETTINGS: [&str; 3] = ["optional", "outside", "everyone"];

/// What people and tools say.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Claimed {
    /// The merge request's disclosure; `None` until given.
    pub disclosure: Option<Disclosure>,
    pub trailers: Vec<TrailerClaim>,
}

/// A merge request's (or one change version's) AI involvement.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Involvement {
    pub observed: Observed,
    pub claimed: Claimed,
    /// Whether the repository requires a disclosure of this merge request.
    pub disclosure_required: bool,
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
            || self.claimed.disclosure.is_some()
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
        let disclosure = slath_db::ai_disclosures::get(&self.pool, m.id)
            .await?
            .map(Disclosure::from);
        let disclosure_required = self.disclosure_required(&m).await?;
        if m.revisions == 0 {
            return Ok(Involvement {
                claimed: Claimed {
                    disclosure,
                    trailers: Vec::new(),
                },
                disclosure_required,
                ..Involvement::default()
            });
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
                disclosure,
                trailers: r.trailers,
            },
            disclosure_required,
            incomplete: r.incomplete,
            commits_total: r.total,
        })
    }

    /// Whether `m`'s repository requires its disclosure: from everyone,
    /// or from outside contributors when that's who opened it.
    pub(crate) async fn disclosure_required(
        &self,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<bool> {
        Ok(
            match slath_db::ai_disclosures::setting(&self.pool, m.repo_id)
                .await?
                .as_str()
            {
                "everyone" => true,
                "outside" => m.origin == slath_core::origin::Origin::OutsideContributor,
                _ => false,
            },
        )
    }

    /// The merge box's row: unmet while a required disclosure is missing,
    /// otherwise none (a given disclosure, "None" included, meets it).
    pub(crate) async fn disclosure_requirement(
        &self,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Option<crate::mr_reviews::Requirement>> {
        if !self.disclosure_required(m).await?
            || slath_db::ai_disclosures::get(&self.pool, m.id)
                .await?
                .is_some()
        {
            return Ok(None);
        }
        Ok(Some(crate::mr_reviews::unmet(
            "ai_disclosure",
            "AI involvement isn't disclosed; this repository asks for it.",
            "Disclose AI involvement",
        )))
    }

    /// Whether the subject may give `m`'s disclosure: whoever may edit its
    /// description.
    #[must_use]
    pub fn may_disclose(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> bool {
        self.mr_perms(subject, a, m).edit
    }

    /// Gives or replaces a merge request's disclosure. Each level is
    /// `none`, `assisted`, or `generated`; `tools` is optional.
    pub async fn disclose_ai(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        input: &DisclosureInput,
    ) -> Result<Disclosure> {
        use slath_core::involvement::{Level, TOOLS_MAX};
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        if !self.may_disclose(subject, &a, &m) {
            return Err(ServiceError::Forbidden);
        }
        let Subject::User { id: me, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let level = |field: &str, v: &str| {
            Level::parse(v.trim()).map(Level::as_str).ok_or_else(|| {
                ServiceError::invalid(field, "invalid", "Choose none, assisted, or generated.")
            })
        };
        let levels = slath_db::ai_disclosures::Levels {
            code: level("code", &input.code)?,
            tests: level("tests", &input.tests)?,
            docs: level("docs", &input.docs)?,
            review: level("review", &input.review)?,
        };
        let tools = input
            .tools
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        if let Some(t) = tools
            && (t.chars().count() > TOOLS_MAX || t.chars().any(char::is_control))
        {
            return Err(ServiceError::invalid(
                "tools",
                "invalid",
                format!("Use at most {TOOLS_MAX} characters on one line."),
            ));
        }
        let origin = self.origin_of(subject, &a.repo).await?;
        slath_db::ai_disclosures::put(&self.pool, m.id, levels, tools, (*me, origin.as_str()))
            .await?;
        slath_db::ai_disclosures::get(&self.pool, m.id)
            .await?
            .map(Disclosure::from)
            .ok_or(ServiceError::NotFound)
    }

    /// Sets which merge requests need a disclosure (administrators):
    /// `optional`, `outside`, or `everyone`. Audited.
    pub async fn set_ai_disclosure_setting(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        value: &str,
    ) -> Result<()> {
        self.authorize(subject, a, slath_core::authz::Action::RepoSettings)?;
        let Some(value) = DISCLOSURE_SETTINGS.iter().find(|v| **v == value) else {
            return Err(ServiceError::invalid(
                "ai_disclosure",
                "invalid",
                "Choose optional, outside, or everyone.",
            ));
        };
        slath_db::ai_disclosures::set_setting(&self.pool, a.repo.id, value).await?;
        self.audit(
            subject,
            "repo.ai_disclosure",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({ "ai_disclosure": value }),
        )
        .await;
        Ok(())
    }

    /// The repository's disclosure setting.
    pub async fn ai_disclosure_setting(&self, a: &crate::repos::RepoAccess) -> Result<String> {
        Ok(slath_db::ai_disclosures::setting(&self.pool, a.repo.id).await?)
    }

    /// Whether the subject sees every context record of the repository:
    /// with push access, or where records are shown to all readers. Only
    /// then do bound records count in list filters, so a filter never
    /// tells of a record its viewer can't see.
    #[must_use]
    pub fn sees_all_context(&self, subject: &Subject, a: &crate::repos::RepoAccess) -> bool {
        a.repo.context_visibility == "readers"
            || a.can(subject, slath_core::authz::Action::RepoPush)
    }
}
