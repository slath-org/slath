// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lanes of the [merge queue](crate::merge_queue): changes to different
//! projects of a repository are tested and land independently.
//!
//! A change waits only for the earlier ones that it shares a project with,
//! and for theirs. So something else may have landed between the commit that
//! was tested for it and the one that lands. [The lanes](slath_core::lanes)
//! say beforehand that it can't matter; right before landing the two trees
//! are compared, and that's what counts.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use slath_core::ids::{MergeRequestId, RepoId};
use slath_core::lanes::Lanes;
use slath_db::merge_queue::{self as db, Candidate, Entry, Landing};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use uuid::Uuid;

use crate::error::{Result, ServiceError};
use crate::projects::Loaded;
use crate::protections::RequiredCheck;
use crate::{Services, protections};

/// How many merge requests between the tested commit and the one that lands
/// are named.
const NAMED: usize = 20;

/// How changes land on a branch with a queue.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rule {
    /// How long an entry may wait for its checks.
    pub minutes: i32,
    pub lanes: bool,
    /// Checks whose reported targets make entries wait for each other, too.
    pub targets: Vec<RequiredCheck>,
    /// When many wait, so many are tested as one commit; 1 tests each on
    /// its own.
    pub batch: usize,
}

/// The lanes of the entries that one run of the queue has looked at. They
/// don't change while an entry waits, unless the projects do.
#[derive(Default)]
pub(crate) struct Known {
    projects: Arc<Loaded>,
    lanes: HashMap<i64, Lanes>,
}

impl Known {
    pub(crate) fn projects(&self) -> &slath_core::projects::Projects {
        &self.projects.projects
    }
}

/// What was tested, if other changes have landed since.
#[derive(Debug, Clone)]
pub(crate) struct Tested {
    commit: String,
    /// The numbers of the merge requests that weren't part of it.
    others: Vec<i32>,
}

impl Tested {
    /// The commit that lands is the one that was tested.
    pub(crate) fn exactly(commit: &str) -> Self {
        Self {
            commit: commit.to_owned(),
            others: Vec::new(),
        }
    }

    /// For the event of the merge and the ledger.
    pub(crate) fn detail(&self) -> serde_json::Value {
        let named = &self.others[..self.others.len().min(NAMED)];
        let more = self.others.len() - named.len();
        serde_json::json!({"tested_oid": self.commit, "others": named, "more": more})
    }
}

/// The landings on a branch since its head was `target`, if nothing else
/// has moved it. The newest one comes first, as in `landings`.
pub(crate) fn landed_since<'a>(
    landings: &'a [Landing],
    head: &str,
    target: &str,
) -> Option<Vec<&'a Landing>> {
    let (mut at, mut since) = (head, Vec::new());
    while at != target {
        let landing = landings.iter().find(|l| l.landed_oid == at)?;
        if since.len() >= landings.len() {
            // Only if the branch was moved back by hand and landed again.
            return None;
        }
        since.push(landing);
        at = &landing.onto_oid;
    }
    Some(since)
}

/// Whether a candidate still holds what an entry waits for, `ahead`, and
/// besides only what has landed. Other changes may have landed as well.
pub(crate) fn still_fits(
    candidate: &Candidate,
    ahead: &[Uuid],
    landings: &[Landing],
    head: &str,
) -> bool {
    let target = candidate.target_oid.as_deref();
    let Some(since) = target.and_then(|t| landed_since(landings, head, t)) else {
        return false;
    };
    let has_landed = |id: &Uuid| since.iter().any(|l| l.id == *id);
    let holds = |id: &Uuid| ahead.contains(id) || has_landed(id);
    ahead.iter().all(|id| candidate.ahead.contains(id)) && candidate.ahead.iter().all(holds)
}

impl Services {
    /// How changes land on a branch; `None` if it has no queue.
    pub(crate) async fn queue_rule(&self, repo: RepoId, branch: &str) -> Result<Option<Rule>> {
        let rules = slath_db::protections::list(&self.pool, repo).await?;
        let rule = protections::effective(&rules, branch.as_bytes());
        Ok(rule.merge_queue.map(|minutes| Rule {
            minutes,
            lanes: rule.merge_queue_lanes,
            targets: rule.merge_queue_targets,
            batch: usize::try_from(rule.merge_queue_batch).unwrap_or(1).max(1),
        }))
    }

    /// The directories that an entry changes: those of the revision, or of
    /// the changes that land. `None` if nobody can tell.
    pub(crate) async fn folders_of_landing(
        &self,
        m: &MergeRequest,
        head: &str,
    ) -> Option<Vec<String>> {
        let dir = self.repo_path(m.repo_id);
        let revisions = slath_db::merge_requests::revisions(&self.pool, m.id).await;
        let base = revisions.ok()?.pop()?.merge_base_oid?;
        let base = ObjectId::parse(&base).ok()?;
        let head = ObjectId::parse(head).ok()?;
        let paths = slath_git::browse::changed_paths(&self.runner, &dir, Some(&base), &head).await;
        let paths = paths.ok()?;
        let paths: Vec<_> = paths.iter().map(|p| String::from_utf8_lossy(p)).collect();
        let paths = paths.iter().map(AsRef::as_ref);
        Some(slath_core::projects::folders(paths))
    }

    /// Reads the projects of the default branch, which decide about lanes.
    pub(crate) async fn refresh_lanes(&self, repo: RepoId, known: &mut Known) -> Result<()> {
        let repo = slath_db::repos::get(&self.pool, repo).await?;
        let projects = self
            .projects_of(&repo.ok_or(ServiceError::NotFound)?)
            .await?;
        if known.projects.projects != projects.projects {
            known.lanes.clear();
        }
        known.projects = projects;
        Ok(())
    }

    /// The lanes that an entry is in.
    pub(crate) async fn lanes_of(
        &self,
        entry: &Entry,
        rule: &Rule,
        known: &mut Known,
    ) -> Result<Lanes> {
        if !rule.lanes {
            return Ok(Lanes::all());
        }
        if let Some(lanes) = known.lanes.get(&entry.place) {
            return Ok(lanes.clone());
        }
        let mut lanes = Lanes::of(known.projects(), entry.folders.as_deref());
        if !rule.targets.is_empty() {
            match self.targets_of(entry, &rule.targets).await? {
                Some(targets) => lanes.targets = targets,
                // Who knows what it affects?
                None => lanes.all = true,
            }
        }
        known.lanes.insert(entry.place, lanes.clone());
        Ok(lanes)
    }

    /// What the checks say that an entry affects, as reported for its head;
    /// `None` if one of them doesn't say.
    async fn targets_of(
        &self,
        entry: &Entry,
        checks: &[RequiredCheck],
    ) -> Result<Option<BTreeSet<String>>> {
        let id = MergeRequestId::from_uuid(entry.mr_id);
        let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
            return Ok(None);
        };
        let all = slath_db::statuses::for_commit(&self.pool, m.repo_id, &entry.head_oid).await?;
        let mut targets = BTreeSet::new();
        for check in checks {
            let latest = self.latest_counting(&m, check, &all).await?;
            let latest = latest.filter(|s| s.state == "success");
            let Some(reported) = latest.and_then(|s| s.affected_targets.as_ref()) else {
                return Ok(None);
            };
            targets.extend(reported.iter().cloned());
        }
        Ok(Some(targets))
    }

    /// Leaves for those who look at the queue which lanes an entry is in,
    /// and for which other `places` it waits.
    pub(crate) async fn note_plan(
        &self,
        entry: &Entry,
        rule: &Rule,
        (lanes, behind): (&Lanes, &[i64]),
    ) -> Result<()> {
        let plan = rule.lanes.then(|| {
            serde_json::json!({
                "all": lanes.all,
                "projects": lanes.projects,
                "targets": lanes.targets.len(),
                "behind": behind,
            })
        });
        if entry.plan != plan {
            let mr = MergeRequestId::from_uuid(entry.mr_id);
            db::set_plan(&self.pool, mr, plan.as_ref()).await?;
        }
        Ok(())
    }

    /// Whether what lands now differs from the candidate that was tested
    /// only by other projects than those of its entries. That's seen from the
    /// commits: `lanes` were only the plan, and what the candidate has really
    /// changed counts, too.
    pub(crate) async fn differs_only_elsewhere(
        &self,
        repo: RepoId,
        (candidate, lands): (&Candidate, &ObjectId),
        lanes: &[&Lanes],
        known: &Known,
    ) -> Result<bool> {
        let dir = self.repo_path(repo);
        let oid = |s: &str| ObjectId::parse(s).map_err(ServiceError::internal);
        let (base, tested) = (oid(&candidate.base_oid)?, oid(&candidate.commit_oid)?);
        let runner = &self.runner;
        let own = slath_git::browse::changed_paths(runner, &dir, Some(&base), &tested).await;
        let own = own.map_err(ServiceError::internal)?;
        let other = slath_git::browse::changed_paths(runner, &dir, Some(&tested), lands).await;
        let other = other.map_err(ServiceError::internal)?;
        if other.is_empty() {
            return Ok(true);
        }
        let own: Vec<_> = own.iter().map(|p| String::from_utf8_lossy(p)).collect();
        let own = slath_core::projects::folders(own.iter().map(AsRef::as_ref));
        let seen = Lanes::of(known.projects(), Some(&own));
        let lanes: Vec<&Lanes> = lanes.iter().copied().chain([&seen]).collect();
        let allow = |p: &Vec<u8>| lanes.iter().all(|l| l.allow(known.projects(), p));
        Ok(other.iter().all(allow))
    }

    /// What was tested for a candidate that lands as another commit, and
    /// the merge requests that have landed since without being part of it.
    pub(crate) async fn tested_as(
        &self,
        candidate: &Candidate,
        (landings, head): (&[Landing], &str),
    ) -> Result<Tested> {
        let target = candidate.target_oid.as_deref().unwrap_or_default();
        let since = landed_since(landings, head, target).unwrap_or_default();
        let others = since.iter().filter(|l| !candidate.ahead.contains(&l.id));
        let others: Vec<Uuid> = others.flat_map(|l| l.mr_ids.iter().copied()).collect();
        Ok(Tested {
            commit: candidate.commit_oid.clone(),
            others: db::numbers(&self.pool, &others).await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landing(id: u128, onto: &str, landed: &str) -> Landing {
        Landing {
            id: Uuid::from_u128(id),
            mr_ids: vec![Uuid::from_u128(id + 100)],
            landed_oid: landed.to_owned(),
            onto_oid: onto.to_owned(),
        }
    }

    fn candidate(target: Option<&str>, ahead: &[u128]) -> Candidate {
        Candidate {
            id: Uuid::from_u128(9),
            mr_ids: vec![Uuid::from_u128(109)],
            head_oids: vec!["h".to_owned()],
            places: vec![9],
            base_oid: "base".to_owned(),
            commit_oid: "commit".to_owned(),
            target_oid: target.map(str::to_owned),
            ahead: ahead.iter().copied().map(Uuid::from_u128).collect(),
            built: serde_json::json!({}),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn conf_review_29_a_push_breaks_the_line_of_landings() {
        let landings = [landing(3, "c", "d"), landing(1, "a", "b")];
        let ids = |since: Option<Vec<&Landing>>| {
            since.map(|s| s.iter().map(|l| l.id.as_u128()).collect::<Vec<_>>())
        };
        assert_eq!(ids(landed_since(&landings, "d", "d")), Some(vec![]));
        assert_eq!(ids(landed_since(&landings, "d", "c")), Some(vec![3]));
        // Somebody pushed `c` after `b` had landed.
        assert_eq!(ids(landed_since(&landings, "d", "a")), None);
        let whole = [landing(3, "b", "d"), landing(1, "a", "b")];
        assert_eq!(ids(landed_since(&whole, "d", "a")), Some(vec![3, 1]));
        // One that was moved back to where it was, and forward again.
        let circle = [landing(2, "b", "a"), landing(1, "a", "b")];
        assert_eq!(ids(landed_since(&circle, "a", "z")), None);
    }

    #[test]
    fn conf_review_29_a_candidate_fits_while_it_holds_what_is_ahead() {
        let landings = [landing(2, "b", "c"), landing(1, "a", "b")];
        let ids = |ids: &[u128]| ids.iter().copied().map(Uuid::from_u128).collect::<Vec<_>>();
        let fits = |c: &Candidate, ahead: &[u128]| still_fits(c, &ids(ahead), &landings, "c");
        // 1 has landed, 5 is still ahead, and 2 doesn't matter to it.
        let c = candidate(Some("a"), &[1, 5]);
        assert!(fits(&c, &[5]));
        // 5 has left, or was built again as 6.
        assert!(!fits(&c, &[]));
        assert!(!fits(&c, &[6]));
        // The branch was elsewhere.
        assert!(!fits(&candidate(Some("x"), &[5]), &[5]));
        assert!(!fits(&candidate(None, &[5]), &[5]));
    }
}
