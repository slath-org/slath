// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What became of what landed: after each update of a branch, Slath looks
//! whether it undoes something that landed there, or changes its lines again
//! soon. Only Git's history counts, and nobody's word. It shows whether a
//! review tier asks for enough, and never holds anything up.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject};
use slath_core::ids::{RepoId, UserId};
use slath_core::tiers::Tier;
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::landing_outcomes::{self as db, Outcome, Span};
use slath_db::protections::Protection;
use slath_db::worker::JobError;
use slath_git::ipc::RefUpdate;
use slath_git::{ObjectId, aftermath};
use uuid::Uuid;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::protections;
use crate::repos::RepoAccess;

/// At most this many landings with the same digest are compared.
const MAX_SAME: i64 = 20;
/// Digests worked out after one update. The next one goes on.
const MAX_DIGESTS: i64 = 100;

/// The `mr.outcomes` job: compares a push or merge with what landed before.
pub const MR_OUTCOMES: &str = "mr.outcomes";

/// The branches that were there before an update and still are.
fn moved(updates: &[RefUpdate]) -> impl Iterator<Item = (&str, &RefUpdate)> {
    let is_zero = |oid: &str| oid.bytes().all(|b| b == b'0');
    updates.iter().filter_map(move |u| {
        let branch = std::str::from_utf8(u.name.strip_prefix(b"refs/heads/")?).ok()?;
        (!is_zero(&u.old) && !is_zero(&u.new)).then_some((branch, u))
    })
}

fn oid(oid: &str) -> Result<ObjectId> {
    ObjectId::parse(oid).map_err(ServiceError::internal)
}

/// How the landings under one review tier turned out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// `None` where the branch had no tiers.
    pub tier: Option<String>,
    pub landings: i64,
    pub reverted: i64,
    pub changed_again: i64,
    /// Something was too large to compare.
    pub unknown: i64,
    /// It's too early to say.
    pub open: i64,
}

impl Tally {
    /// How many are as they landed.
    #[must_use]
    pub const fn held(&self) -> i64 {
        self.landings - self.reverted - self.changed_again - self.unknown - self.open
    }
}

/// What became of what landed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcomes {
    /// By the tier that applied.
    pub tiers: Vec<Tally>,
    /// By the tier that a check proposed, where one did.
    pub proposed: Vec<Tally>,
}

impl Outcomes {
    fn of(counts: &[db::Count]) -> Self {
        let mut proposed = tally(counts, |c| c.proposed.as_ref());
        proposed.retain(|t| t.tier.is_some());
        Self {
            tiers: tally(counts, |c| c.tier.as_ref()),
            proposed,
        }
    }
}

/// Adds up the counts of several branches, by what `tier` names, in the
/// order of the names.
fn tally(counts: &[db::Count], tier: impl Fn(&db::Count) -> Option<&String>) -> Vec<Tally> {
    let mut out: Vec<Tally> = Vec::new();
    for c in counts {
        let tier = tier(c).cloned();
        let i = out.iter().position(|t| t.tier == tier);
        let i = i.unwrap_or_else(|| {
            out.push(Tally {
                tier,
                ..Tally::default()
            });
            out.len() - 1
        });
        let t = &mut out[i];
        t.landings += c.landings;
        t.reverted += c.reverted;
        t.changed_again += c.changed_again;
        t.unknown += c.unknown;
        t.open += c.open;
    }
    out.sort_by(|a, b| (a.tier.is_none(), &a.tier).cmp(&(b.tier.is_none(), &b.tier)));
    out
}

/// For how many days outcomes are counted, unless somebody asks for others.
pub const DAYS: i32 = 90;
const MOST_DAYS: i32 = 3650;

impl Services {
    /// For how many days a change of lines that have landed is an outcome.
    pub(crate) fn outcome_window(&self) -> i32 {
        i32::try_from(self.config.maintenance.outcome_days).unwrap_or(i32::MAX)
    }

    /// What became of what landed in the last `days` on one branch, or on
    /// all.
    pub async fn landing_outcomes(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        branch: Option<&str>,
        days: Option<i32>,
    ) -> Result<Outcomes> {
        let a = self.mrs_access(subject, ns, repo, Action::RepoRead).await?;
        let days = days.unwrap_or(DAYS);
        if !(1..=MOST_DAYS).contains(&days) {
            let range = format!("Use between 1 and {MOST_DAYS} days.");
            return Err(ServiceError::invalid("days", "invalid", range));
        }
        let of = (days, self.outcome_window());
        let counts = db::count(&self.pool, a.repo.id, branch, of).await?;
        Ok(Outcomes::of(&counts))
    }

    /// The same for what landed under the tiers of each of these branch
    /// rules, in the order of the rule, without tiers that nothing landed
    /// under.
    pub async fn rule_outcomes(
        &self,
        a: &RepoAccess,
        rules: &[Protection],
    ) -> Result<Vec<Outcomes>> {
        let ladders: Vec<Vec<Tier>> = rules.iter().map(protections::tiers_of).collect();
        if ladders.iter().all(Vec::is_empty) {
            return Ok(vec![Outcomes::default(); rules.len()]);
        }
        let of = (DAYS, self.outcome_window());
        let counts = db::count(&self.pool, a.repo.id, None, of).await?;
        let of_rule = |(rule, ladder): (&Protection, &Vec<Tier>)| {
            let is_its = |c: &&db::Count| {
                protections::glob_match(rule.pattern.as_bytes(), c.branch.as_bytes())
            };
            let its: Vec<db::Count> = counts.iter().filter(is_its).cloned().collect();
            let place = |t: &Tally| ladder.iter().position(|l| Some(&l.name) == t.tier.as_ref());
            let mut of = Outcomes::of(&its);
            for tallies in [&mut of.tiers, &mut of.proposed] {
                tallies.retain(|t| place(t).is_some());
                tallies.sort_by_key(place);
            }
            of
        };
        Ok(rules.iter().zip(&ladders).map(of_rule).collect())
    }

    /// For how many days a change of lines that have landed counts.
    #[must_use]
    pub fn outcome_days(&self) -> u32 {
        self.config.maintenance.outcome_days
    }

    /// Follow-up of a push or merge: has it compared with what landed
    /// before, if anything has on its branches.
    pub(crate) async fn compare_with_landings(
        &self,
        repo: RepoId,
        push: Uuid,
        updates: &[RefUpdate],
    ) -> Result<()> {
        let branches: Vec<String> = moved(updates).map(|(b, _)| b.to_owned()).collect();
        if branches.is_empty() || !db::is_watched(&self.pool, repo, &branches).await? {
            return Ok(());
        }
        let payload = serde_json::json!({"repo_id": repo.to_string(), "push_id": push});
        let job = NewJob::new("default", MR_OUTCOMES, payload);
        let job = job.dedupe_key(format!("{MR_OUTCOMES}:{push}"));
        slath_db::jobs::enqueue(&self.pool, &job).await?;
        Ok(())
    }

    /// The `mr.outcomes` job.
    pub(crate) async fn run_outcomes(&self, job: &LeasedJob) -> std::result::Result<(), JobError> {
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo: Option<RepoId> = text("repo_id").and_then(|id| id.parse().ok());
        let push: Option<Uuid> = text("push_id").and_then(|id| id.parse().ok());
        let (Some(repo), Some(push)) = (repo, push) else {
            return Err(JobError::Permanent("the payload isn’t valid".to_owned()));
        };
        let note = async {
            let Some((pusher, updates)) = slath_db::refs::push_updates(&self.pool, push).await?
            else {
                return Ok(());
            };
            for (branch, u) in moved(&updates) {
                let step = (oid(&u.old)?, oid(&u.new)?);
                self.note_undone((repo, branch), pusher, &step).await?;
                self.note_changed_again((repo, branch), &step).await?;
            }
            Ok(())
        };
        note.await
            .map_err(|e: ServiceError| JobError::Retry(e.to_string()))
    }

    /// Marks what `step` undoes exactly, as a whole or with one of its
    /// commits. `by` has made it.
    async fn note_undone(
        &self,
        on: (RepoId, &str),
        by: Option<UserId>,
        step: &(ObjectId, ObjectId),
    ) -> Result<()> {
        let dir = self.repo_path(on.0);
        let limits = &self.config.limits;
        let digest = async |from: &ObjectId, to: &ObjectId| {
            let max = limits.outcome_patch_bytes;
            let digest = aftermath::patch_digest(&self.runner, &dir, (from, to), max).await;
            digest.map_err(ServiceError::internal)
        };
        // This update can be a landing itself, and what follows it can come
        // first: whoever comes first works out what's missing.
        for l in db::without_digest(&self.pool, on, MAX_DIGESTS).await? {
            let undo = digest(&oid(&l.after)?, &oid(&l.before)?).await?;
            db::set_digest(&self.pool, l.id, undo.as_ref()).await?;
        }
        let max = limits.outcome_commits;
        let commits = aftermath::steps(&self.runner, &dir, &step.0, &step.1, max).await;
        let commits = commits.map_err(ServiceError::internal)?.unwrap_or_default();
        let single = commits.iter().filter(|commit| *commit != step);
        for later in std::iter::once(step).chain(single) {
            let Some(patch) = digest(&later.0, &later.1).await? else {
                continue;
            };
            for l in db::maybe_undone(&self.pool, on, &patch, MAX_SAME).await? {
                let landed = (&oid(&l.before)?, &oid(&l.after)?);
                let later = (&later.0, &later.1);
                let is_undone = aftermath::undoes(&self.runner, &dir, landed, later).await;
                if is_undone.map_err(ServiceError::internal)? {
                    self.set_outcome((on.0, by), &[l.id], Outcome::Reverted, later.1)
                        .await?;
                    // The one before it with the same lines still stands.
                    break;
                }
            }
        }
        Ok(())
    }

    /// Marks what landed in the last days and has lines that `step` removes
    /// or replaces.
    async fn note_changed_again(
        &self,
        on: (RepoId, &str),
        step: &(ObjectId, ObjectId),
    ) -> Result<()> {
        let mut recent = db::recent(&self.pool, on, self.outcome_window()).await?;
        recent.retain(|l| l.after != step.1.as_str());
        let Some(oldest) = recent.first() else {
            return Ok(());
        };
        let (dir, since) = (self.repo_path(on.0), oid(&oldest.before)?);
        let limits = &self.config.limits;
        let commits = aftermath::steps(&self.runner, &dir, &since, &step.0, limits.outcome_history);
        let commits = commits.await.map_err(ServiceError::internal)?;
        let max = (limits.outcome_patch_bytes, limits.outcome_files);
        let changed =
            aftermath::changes_lines_of(&self.runner, &dir, (&step.0, &step.1), &since, max);
        let changed = changed.await.map_err(ServiceError::internal)?;
        let (Some(commits), Some(changed)) = (commits, changed) else {
            let ids: Vec<Uuid> = recent.iter().map(|l| l.id).collect();
            return Ok(db::set_incomplete(&self.pool, &ids).await?);
        };
        let brought = landings_of(&recent, &commits);
        let mut again: Vec<Uuid> = changed
            .iter()
            .filter_map(|commit| brought.get(commit.as_str()).copied())
            .collect();
        again.sort_unstable();
        again.dedup();
        self.set_outcome((on.0, None), &again, Outcome::ChangedAgain, &step.1)
            .await
    }

    async fn set_outcome(
        &self,
        (repo, by): (RepoId, Option<UserId>),
        landings: &[Uuid],
        outcome: Outcome,
        commit: &ObjectId,
    ) -> Result<()> {
        if landings.is_empty() {
            return Ok(());
        }
        let mr = db::brought_by(&self.pool, repo, commit.as_str()).await?;
        let how = (commit.as_str(), mr.map(|(id, _)| id));
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        for (id, is_part) in db::set_outcome(&mut *tx, landings, outcome, how).await? {
            if outcome != Outcome::Reverted {
                continue;
            }
            let what = serde_json::json!({
                "commit": commit.as_str(), "merge_request": mr.map(|(_, n)| n), "part": is_part,
            });
            let of = ("merge_request", *id.as_uuid());
            slath_db::issues::insert_event(&mut *tx, repo, of.0, of.1, by, "reverted", &what)
                .await?;
        }
        tx.commit().await.map_err(ServiceError::internal)
    }
}

/// Which landing brought each commit of a branch's own line; `commits` are
/// the newest first, each with the one before it.
fn landings_of<'a>(
    landings: &[Span],
    commits: &'a [(ObjectId, ObjectId)],
) -> HashMap<&'a str, Uuid> {
    let at: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, (_, commit))| (commit.as_str(), i))
        .collect();
    let mut brought = HashMap::new();
    for l in landings {
        let Some(&newest) = at.get(l.after.as_str()) else {
            continue;
        };
        for (parent, commit) in &commits[newest..] {
            brought.insert(commit.as_str(), l.id);
            if parent.as_str() == l.before {
                break;
            }
        }
    }
    brought
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(n: u8) -> ObjectId {
        ObjectId::parse(format!("{n:040x}").as_bytes()).expect("an object ID")
    }

    #[test]
    fn a_landing_brought_all_commits_since_the_one_before_it() {
        // 0 – 1 – 2 – 3 – 4, where 1 and 2 landed together, 3 was pushed, and
        // 4 landed alone.
        let commits: Vec<_> = (0..4).rev().map(|n| (commit(n), commit(n + 1))).collect();
        let span = |id, before, after| Span {
            id: Uuid::from_u128(id),
            before: commit(before).as_str().to_owned(),
            after: commit(after).as_str().to_owned(),
        };
        // The last one was forced away.
        let landings = [span(1, 0, 2), span(2, 3, 4), span(3, 4, 9)];
        let brought = landings_of(&landings, &commits);
        let of = |n| brought.get(commit(n).as_str()).map(Uuid::as_u128);
        assert_eq!(
            [of(1), of(2), of(3), of(4)],
            [Some(1), Some(1), None, Some(2)]
        );
    }
}
