// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the [merge queue](crate::merge_queue) does with its entries: it
//! builds the commits that would land, has them tested, and lands them.
//!
//! One job takes the queue of a branch as far as it gets, whatever has
//! happened. It can run twice, also at the same time: each step holds for
//! only one of them.

use std::collections::BTreeSet;

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_core::lanes::{Lanes, Line};
use slath_db::merge_queue::{self as db, Candidate, Entry, Landing, NewCandidate};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use uuid::Uuid;

use crate::error::{Result, ServiceError};
use crate::merge::MergeInput;
use crate::merge_queue::Left;
use crate::merge_queue_lanes::{Known, Rule, Tested, still_fits};
use crate::notifications::MrActivity;
use crate::repos::RepoAccess;
use crate::{ConflictCode, Services, ci_queue_runs, conflicts};

/// More than a full queue needs. The rest is for the next job.
const MAX_STEPS: usize = 100;
/// How far back the landings on a branch are looked at. A candidate that's
/// older than so many is built again.
const LANDINGS: i64 = 200;
/// Why a candidate was tested in vain.
const CHANGED: &str = "What's ahead of it changed.";

/// A result that was built, and tested, before it lands.
#[derive(Debug, Clone)]
pub(crate) struct Built {
    candidate: Uuid,
    /// The target's head that it was built on.
    base: ObjectId,
    result: ObjectId,
    /// The rest of the stack, if only a part of it lands and the rest had
    /// to be written anew.
    pub rest: Option<ObjectId>,
    /// The signed commits that a rebase wrote anew: (original, new).
    pub signatures: Vec<(String, String)>,
    /// With lanes, the commit that was tested, if this is another one.
    tested: Option<Tested>,
}

/// What a candidate keeps of each of its entries, first to last.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Part {
    /// The branch with this one and those before it.
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signatures: Vec<(String, String)>,
}

/// What lands for a candidate.
pub(crate) struct Lands {
    pub base: ObjectId,
    pub parts: Vec<Part>,
    /// What was tested, if that's another commit.
    pub tested: Option<Tested>,
}

impl Lands {
    /// The very commits that were tested.
    fn of(c: &Candidate) -> Result<Self> {
        Ok(Self {
            base: oid(&c.base_oid)?,
            parts: serde_json::from_value(c.built.clone()).map_err(ServiceError::internal)?,
            tested: None,
        })
    }
}

impl Built {
    fn of(candidate: Uuid, lands: Lands) -> Result<Self> {
        let mut parts = lands.parts.into_iter();
        let (Some(part), None) = (parts.next(), parts.next()) else {
            return Err(ServiceError::internal("the candidate isn't of one entry"));
        };
        Ok(Self {
            candidate,
            base: lands.base,
            result: oid(&part.commit)?,
            rest: part.rest.as_deref().map(oid).transpose()?,
            signatures: part.signatures,
            tested: lands.tested,
        })
    }

    /// Takes the entry out of the queue before the branch moves, in the
    /// transaction of the merge. Whoever has left meanwhile doesn't land.
    pub(crate) async fn claim(tx: &mut sqlx::PgConnection, m: &MergeRequest) -> Result<()> {
        if db::take(tx, m.id).await?.is_some() {
            return Ok(());
        }
        let why = "It has left the merge queue.";
        Err(ServiceError::coded(ConflictCode::MergeQueue, why))
    }

    /// The result, if the target of `m` is still where it was built on.
    pub(crate) fn on(&self, target: &ObjectId, m: &MergeRequest) -> Result<&ObjectId> {
        if self.base == *target {
            return Ok(&self.result);
        }
        Err(conflicts::ref_moved(
            &format!("refs/heads/{}", m.target_branch),
            "The target branch moved.",
        ))
    }

    /// Notes in the transaction of the merge that it came from the queue,
    /// and what was tested.
    pub(crate) async fn landed(
        &self,
        tx: &mut sqlx::PgConnection,
        (m, user): (&MergeRequest, UserId),
        detail: &mut serde_json::Value,
    ) -> Result<()> {
        let (base, result) = (self.base.as_str(), self.result.as_str());
        db::land(&mut *tx, self.candidate, (base, result)).await?;
        note_tested(tx, (m, user), (self.tested.as_ref(), result), &[], detail).await
    }
}

/// Notes for a merge that it came from the queue, that the branch has moved
/// to `landed`, what was `tested` if that's another commit, and the `batch`
/// that it was tested in.
pub(crate) async fn note_tested(
    tx: &mut sqlx::PgConnection,
    (m, user): (&MergeRequest, UserId),
    (tested, landed): (Option<&Tested>, &str),
    batch: &[i32],
    detail: &mut serde_json::Value,
) -> Result<()> {
    detail["queue"] = true.into();
    let mut entry = tested.map_or_else(|| Tested::exactly(landed).detail(), Tested::detail);
    if tested.is_some() {
        detail["tested"] = entry.clone();
    }
    entry["landed_oid"] = landed.into();
    if !batch.is_empty() {
        let others = batch.iter().filter(|n| **n != m.number);
        detail["tested_with"] = others.copied().collect();
        entry["batch"] = batch.into();
    }
    let entry = slath_db::mr_ledger::NewEntry {
        revision_seq: Some(m.revisions),
        kind: "queue_tested",
        detail: entry,
        actor: Some(user),
        ..Default::default()
    };
    slath_db::mr_ledger::append(&mut *tx, m.id, &entry).await?;
    Ok(())
}

pub(crate) fn oid(s: &str) -> Result<ObjectId> {
    ObjectId::parse(s).map_err(ServiceError::internal)
}

/// Whether an error is about the merge request, and not about the server,
/// and what it says.
pub(crate) fn refusal(e: ServiceError) -> Result<String> {
    match e {
        ServiceError::Conflict(c) => Ok(c.detail),
        ServiceError::Invalid(fields) => {
            let messages: Vec<String> = fields.into_iter().map(|f| f.message).collect();
            Ok(messages.join(" "))
        }
        ServiceError::Forbidden | ServiceError::NotFound | ServiceError::Blocked => {
            Ok("Whoever added it can't merge it anymore.".to_owned())
        }
        e => Err(e),
    }
}

/// What to do with the first candidate of a line.
enum Verdict {
    Lands,
    Waits,
    /// The entry at this place in the candidate can't land.
    Leaves(usize, Left),
    /// One of its entries can't, but nobody knows which.
    Splits(Left),
}

/// A queue as one step sees it.
pub(crate) struct Queue {
    pub repo: RepoId,
    /// The commit that the branch points to.
    pub head: ObjectId,
    pub rule: Rule,
    pub entries: Vec<Entry>,
    /// The candidates that are tested.
    pub open: Vec<Candidate>,
    /// What has landed last, the newest first.
    pub landings: Vec<Landing>,
}

/// An entry whose turn it may be, and what the step knows so far.
pub(crate) struct Turn<'a> {
    pub at: usize,
    /// The lanes of all entries.
    pub lanes: &'a [Lanes],
    /// The entries before it.
    pub line: &'a Line,
    /// Those that it waits for.
    pub ahead: &'a BTreeSet<usize>,
    /// How many more commits may be tested behind them.
    pub room: usize,
}

/// An entry that is built, tested, or landing.
pub(crate) struct Member<'a> {
    pub entry: &'a Entry,
    pub m: MergeRequest,
}

/// How far an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stand {
    /// Its candidate, as the place in [`Queue::open`].
    Tested(usize),
    /// Its turn to be tested hasn't come.
    Waits,
    /// It doesn't work with what's ahead of it.
    Refused,
}

/// What a candidate is built on.
struct Base {
    /// The commit, if there's one already with all that's ahead.
    commit: Option<String>,
    /// The candidates in it that haven't landed yet.
    ahead: Vec<Uuid>,
    /// Tells it from others.
    key: String,
}

impl Queue {
    /// How many commits are tested at once.
    fn most(&self, limits: &slath_core::config::Limits) -> usize {
        if self.rule.lanes {
            limits.merge_queue_lane_candidates
        } else {
            limits.merge_queue_candidates
        }
    }

    /// What an entry is built on that waits for those at the places `ahead`.
    fn base(&self, ahead: &BTreeSet<usize>, stands: &[Stand]) -> Base {
        let candidates = tested_of(ahead, stands).into_iter();
        let candidates: Vec<&Candidate> = candidates.map(|at| &self.open[at]).collect();
        let head = self.head.as_str();
        let ids: Vec<Uuid> = candidates.iter().map(|c| c.id).collect();
        let commit = match candidates.split_last() {
            None => Some(head),
            // Without lanes everything is in one line. With them the last
            // one may not hold all of it, or miss what has landed since.
            Some((last, others)) => {
                let holds_all = others.iter().all(|c| last.ahead.contains(&c.id));
                let is_current = last.target_oid.as_deref() == Some(head) && holds_all;
                (is_current || !self.rule.lanes).then_some(last.commit_oid.as_str())
            }
        };
        let key = commit.map_or_else(
            || {
                let ids: Vec<String> = ids.iter().map(Uuid::to_string).collect();
                format!("{head}+{}", ids.join("+"))
            },
            str::to_owned,
        );
        Base {
            commit: commit.map(str::to_owned),
            ahead: ids,
            key,
        }
    }

    /// The place of the candidate that starts with an entry, if it's still
    /// good.
    fn candidate_of(&self, turn: &Turn<'_>, base: &Base) -> Option<usize> {
        let (head, landings) = (self.head.as_str(), self.landings.as_slice());
        let place = self.entries[turn.at].place;
        self.open.iter().position(|c| {
            c.places.first() == Some(&place)
                && (base.commit.as_ref() == Some(&c.base_oid)
                    || self.rule.lanes && still_fits(c, &base.ahead, landings, head))
                && self.is_whole(turn, c)
        })
    }
}

/// The candidates that hold these entries, as the places in
/// [`Queue::open`].
fn tested_of(entries: &BTreeSet<usize>, stands: &[Stand]) -> BTreeSet<usize> {
    let tested = entries.iter().filter_map(|&i| match stands[i] {
        Stand::Tested(candidate) => Some(candidate),
        Stand::Waits | Stand::Refused => None,
    });
    tested.collect()
}

/// What became of building a candidate.
enum Attempt {
    Built,
    /// It can't be merged into what's ahead of it, maybe for conflicts in
    /// these files.
    Refused(Left, Vec<String>),
}

impl Services {
    /// The `merge_queue.advance` job.
    pub(crate) async fn run_merge_queue(
        &self,
        job: &slath_db::jobs::LeasedJob,
    ) -> std::result::Result<(), slath_db::worker::JobError> {
        use slath_db::worker::JobError;
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo: Option<RepoId> = text("repo_id").and_then(|id| id.parse().ok());
        let (Some(repo), Some(branch)) = (repo, text("branch")) else {
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        let retry = |e: ServiceError| JobError::Retry(e.to_string());
        let mut known = Known::default();
        for _ in 0..MAX_STEPS {
            let step = self.queue_step(repo, branch, &mut known).await;
            if !step.map_err(retry)? {
                return Ok(());
            }
        }
        self.wake_queue(repo, branch).await;
        Ok(())
    }

    /// Lands, removes, or builds one entry. Returns whether anything
    /// changed, so that there may be more to do.
    async fn queue_step(&self, repo: RepoId, branch: &str, known: &mut Known) -> Result<bool> {
        let target = RefName::branch(branch.as_bytes()).map_err(ServiceError::internal)?;
        // A landing keeps this lock from before it moves the branch until its
        // entry is gone, so the branch and the entries fit together.
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, repo, branch).await?;
        let entries = db::entries(&mut *tx, repo, branch).await?;
        let open = db::candidates(&mut *tx, repo, branch).await?;
        if entries.is_empty() && open.is_empty() {
            return Ok(false);
        }
        let head = slath_git::refs::read(&self.runner, &self.repo_path(repo), &target)
            .await
            .map_err(ServiceError::internal)?;
        let landings = db::landings(&mut *tx, repo, branch, LANDINGS).await?;
        let changed = db::changed(&mut *tx, repo, branch).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let rule = self.queue_rule(repo, branch).await?;
        let (Some(rule), Some(head)) = (rule, head) else {
            let Some(entry) = entries.first() else {
                self.drop_candidates(repo, open).await?;
                return Ok(false);
            };
            let why = Left::new("no_queue", format!("{branch} has no merge queue anymore."));
            return self.drop_entry(entry, &why).await;
        };
        if let Some(entry) = entries.iter().find(|e| changed.contains(&e.mr_id)) {
            return self.drop_changed(entry).await;
        }
        if rule.lanes {
            self.refresh_lanes(repo, known).await?;
        }
        let queue = Queue {
            repo,
            head,
            rule,
            entries,
            open,
            landings,
        };
        let mut lanes = Vec::with_capacity(queue.entries.len());
        for entry in &queue.entries {
            lanes.push(self.lanes_of(entry, &queue.rule, known).await?);
        }
        let (mut line, mut stands) = (Line::default(), Vec::new());
        let (most, in_line) = (
            queue.most(&self.config.limits),
            self.config.limits.merge_queue_candidates,
        );
        let mut kept: BTreeSet<usize> = BTreeSet::new();
        for (at, entry) in queue.entries.iter().enumerate() {
            let is_full = kept.len() >= most;
            if is_full && !queue.rule.lanes {
                break;
            }
            let ahead = line.ahead_of(&lanes[at]);
            let behind: Vec<i64> = ahead.iter().map(|&i| queue.entries[i].place).collect();
            self.note_plan(entry, &queue.rule, (&lanes[at], &behind))
                .await?;
            let in_batch = |c: &&usize| queue.open[**c].places.contains(&entry.place);
            let tested = tested_of(&ahead, &stands);
            let stand = if let Some(candidate) = kept.iter().find(in_batch) {
                Stand::Tested(*candidate)
            } else if is_full
                || tested.len() >= in_line
                || ahead.iter().any(|&i| stands[i] == Stand::Waits)
            {
                Stand::Waits
            } else {
                let turn = Turn {
                    at,
                    lanes: &lanes,
                    line: &line,
                    ahead: &ahead,
                    room: (most - kept.len()).min(in_line - tested.len()),
                };
                match self.stand(&queue, &turn, &stands, known).await? {
                    Some(stand) => stand,
                    None => return Ok(true),
                }
            };
            if let Stand::Tested(candidate) = &stand {
                kept.insert(*candidate);
            }
            // One that was refused may work without what's ahead, so those
            // behind it don't wait for it.
            if stand != Stand::Refused {
                line.push(at, lanes[at].clone(), ahead);
            }
            stands.push(stand);
        }
        let stale = queue.open.into_iter().enumerate();
        let stale = stale.filter(|(at, _)| !kept.contains(at));
        self.drop_candidates(repo, stale.map(|(_, c)| c).collect())
            .await?;
        Ok(false)
    }

    /// How an entry stands that waits only for others that are tested.
    /// `None` if something has changed, so that the queue has to be read
    /// again.
    async fn stand(
        &self,
        queue: &Queue,
        turn: &Turn<'_>,
        stands: &[Stand],
        known: &Known,
    ) -> Result<Option<Stand>> {
        let entry = &queue.entries[turn.at];
        let is_first = turn.ahead.is_empty();
        let base = queue.base(turn.ahead, stands);
        // If what refused it has landed, it can't wait for that anymore:
        // it's built once more, and leaves.
        if !is_first && entry.refused_on.as_ref() == Some(&base.key) {
            return Ok(Some(Stand::Refused));
        }
        let Some(found) = queue.candidate_of(turn, &base) else {
            let batch = queue.batch(turn, queue.size(turn));
            let Some(members) = self.members(queue, &batch).await? else {
                return Ok(None);
            };
            let built = self
                .build_candidate(queue, &members, turn.ahead, &base)
                .await?;
            return match built {
                Attempt::Built => Ok(None),
                Attempt::Refused(why, _) if is_first => {
                    self.leave_queue(&members[0].m, None, &why).await?;
                    Ok(None)
                }
                Attempt::Refused(why, files) => {
                    let why = match files.as_slice() {
                        [] => why.detail,
                        files => {
                            format!("It conflicts with a change ahead in: {}.", files.join(", "))
                        }
                    };
                    let id = members[0].m.id;
                    db::set_refused(&self.pool, id, Some((&why, &base.key))).await?;
                    Ok(Some(Stand::Refused))
                }
            };
        };
        if !is_first {
            return Ok(Some(Stand::Tested(found)));
        }
        let candidate = &queue.open[found];
        let batch = queue.batch(turn, candidate.places.len());
        let Some(members) = self.members(queue, &batch).await? else {
            return Ok(None);
        };
        let verdict = self.verdict(&members, candidate, queue.rule.minutes);
        match verdict.await? {
            Verdict::Waits => return Ok(Some(Stand::Tested(found))),
            Verdict::Leaves(at, why) => self.leave_queue(&members[at].m, None, &why).await?,
            Verdict::Splits(why) => self.split_batch(queue, candidate, &why).await?,
            Verdict::Lands => {
                let lanes: Vec<&Lanes> = batch.iter().map(|&at| &turn.lanes[at]).collect();
                let landed = self
                    .land_candidate(queue, &members, candidate, (&lanes, known))
                    .await?;
                if let Some((at, why)) = landed {
                    self.leave_queue(&members[at].m, None, &why).await?;
                }
            }
        }
        Ok(None)
    }

    /// The entries at these places, with their merge requests. `None` if
    /// one has been deleted meanwhile, and its entry with it.
    async fn members<'a>(
        &self,
        queue: &'a Queue,
        places: &[usize],
    ) -> Result<Option<Vec<Member<'a>>>> {
        let mut members = Vec::with_capacity(places.len());
        for &at in places {
            let entry = &queue.entries[at];
            let id = MergeRequestId::from_uuid(entry.mr_id);
            let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
                return Ok(None);
            };
            members.push(Member { entry, m });
        }
        Ok(Some(members))
    }

    /// Takes out an entry whose merge request isn't what was added.
    async fn drop_changed(&self, entry: &Entry) -> Result<bool> {
        let id = MergeRequestId::from_uuid(entry.mr_id);
        if let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await?
            && let Some(why) = no_longer_valid(entry, &m)
        {
            self.leave_queue(&m, None, &why).await?;
        }
        Ok(true)
    }

    async fn drop_entry(&self, entry: &Entry, why: &Left) -> Result<bool> {
        let id = MergeRequestId::from_uuid(entry.mr_id);
        if let Some(m) = slath_db::merge_requests::get_by_id(&self.pool, id).await? {
            self.leave_queue(&m, None, why).await?;
        }
        Ok(true)
    }

    /// Stops testing what isn't going to land.
    async fn drop_candidates(&self, repo: RepoId, stale: Vec<Candidate>) -> Result<()> {
        let ids: Vec<Uuid> = stale.iter().map(|c| c.id).collect();
        if !ids.is_empty() {
            db::end_candidates(&self.pool, &ids, "dropped", Some(CHANGED)).await?;
            self.clean_up(repo, &stale).await;
        }
        Ok(())
    }

    /// Who added an entry, and their access, if they may still merge.
    pub(crate) async fn queuer(&self, entry: &Entry) -> Result<Option<(Subject, RepoAccess)>> {
        let id = UserId::from_uuid(entry.added_by);
        let Some(user) = slath_db::users::get(&self.pool, id).await? else {
            return Ok(None);
        };
        let subject = crate::notifications::user_subject(id, &user);
        let repo = RepoId::from_uuid(entry.repo_id);
        match self
            .repo_access_by_id(&subject, repo, Action::RepoRead)
            .await
        {
            Ok(a) if a.can(&subject, Action::MrMerge) => Ok(Some((subject, a))),
            Ok(_)
            | Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Builds the commit that lands if everything `ahead` does, and has it
    /// tested: that of the first member, with as many of the others on top
    /// as fit.
    async fn build_candidate(
        &self,
        queue: &Queue,
        members: &[Member<'_>],
        ahead: &BTreeSet<usize>,
        base: &Base,
    ) -> Result<Attempt> {
        let refused = |e: ServiceError| {
            let (reason, files) = match &e {
                ServiceError::Forbidden => ("no_permission", Vec::new()),
                ServiceError::Conflict(c) if c.code == ConflictCode::MergeConflicts => {
                    ("conflicts", c.paths())
                }
                _ => ("requirements", Vec::new()),
            };
            Ok(Attempt::Refused(Left::new(reason, refusal(e)?), files))
        };
        let on = match &base.commit {
            Some(commit) => oid(commit)?,
            None => match self.build_all(queue, ahead).await {
                Ok(on) => on,
                Err(e) => return refused(e),
            },
        };
        let (mut parts, mut tip): (Vec<Part>, _) = (Vec::new(), on.clone());
        for member in members {
            match self.build_member(member, &tip).await {
                Ok(part) => {
                    tip = oid(&part.commit)?;
                    parts.push(part);
                }
                Err(e) if parts.is_empty() => return refused(e),
                // The next one to be built is that one then, and it hears
                // why it doesn't fit.
                Err(e) => {
                    refusal(e)?;
                    break;
                }
            }
        }
        let members = &members[..parts.len()];
        let Some(Member { entry: last, m }) = members.last() else {
            return Err(ServiceError::internal("a candidate without entries"));
        };
        let mr_ids: Vec<Uuid> = members.iter().map(|member| member.entry.mr_id).collect();
        let heads = members.iter().map(|member| member.entry.head_oid.clone());
        let places: Vec<i64> = members.iter().map(|member| member.entry.place).collect();
        let (branch, target) = (last.target_branch.as_str(), queue.head.as_str());
        let new = NewCandidate {
            repo: queue.repo,
            target_branch: branch,
            mr_ids: &mr_ids,
            head_oids: &heads.collect::<Vec<_>>(),
            places: &places,
            base_oid: on.as_str(),
            commit_oid: tip.as_str(),
            target_oid: target,
            ahead: &base.ahead,
            built: &serde_json::to_value(parts).map_err(ServiceError::internal)?,
        };
        // A fast-forward adds nothing that wasn't tested.
        let is_tested = self.have_passed(members, tip.as_str()).await?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, queue.repo, branch).await?;
        let now = db::entries(&mut *tx, queue.repo, branch).await?;
        let is_there = |place| now.iter().any(|e| e.place == place);
        if !places.iter().copied().all(is_there) {
            // One has landed or left meanwhile.
            return Ok(Attempt::Built);
        }
        let open = db::candidates(&mut *tx, queue.repo, branch).await?;
        let holds = |c: &&Candidate| c.places.iter().any(|place| places.contains(place));
        let known: Vec<Uuid> = queue.open.iter().map(|c| c.id).collect();
        if open.iter().filter(holds).any(|c| !known.contains(&c.id)) {
            // Another job was faster.
            return Ok(Attempt::Built);
        }
        let stale: Vec<Candidate> = open.into_iter().filter(|c| holds(&c)).collect();
        let ids: Vec<Uuid> = stale.iter().map(|c| c.id).collect();
        db::end_candidates(&mut *tx, &ids, "dropped", Some(CHANGED)).await?;
        let Some(id) = db::insert_candidate(&mut *tx, &new).await? else {
            return Ok(Attempt::Built);
        };
        for member in members {
            db::set_refused(&mut *tx, member.m.id, None).await?;
        }
        if !is_tested {
            // Who has added what's in it, the last one last.
            let people = ahead.iter().map(|&i| queue.entries[i].added_by);
            let people = people.chain(members.iter().map(|member| member.entry.added_by));
            let people: Vec<Uuid> = people.collect();
            slath_db::jobs::enqueue(&mut *tx, &ci_queue_runs::trigger(id, &people)).await?;
        }
        // Before others can see the candidate, so that it always has its
        // commit. If the transaction fails, the next one moves the refs.
        let dir = self.repo_path(queue.repo);
        for member in members {
            let number = u32::try_from(member.m.number).map_err(ServiceError::internal)?;
            let name = slath_git::refs::mr_queued(number);
            slath_git::refs::set(&self.runner, &dir, &name, &tip)
                .await
                .map_err(ServiceError::internal)?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        let stale = stale.into_iter().filter(|c| c.commit_oid != tip.as_str());
        self.clean_up(queue.repo, &stale.collect::<Vec<_>>()).await;
        if !is_tested {
            let queuer = UserId::from_uuid(last.added_by);
            let numbers: Vec<i32> = members.iter().map(|member| member.m.number).collect();
            self.webhook_candidate(queuer, (m, &numbers), (tip.as_str(), on.as_str()))
                .await;
        }
        Ok(Attempt::Built)
    }

    /// Whether a commit has passed what the branch requires of each of
    /// these.
    async fn have_passed(&self, members: &[Member<'_>], commit: &str) -> Result<bool> {
        for Member { entry, m } in members {
            let Some((_, a)) = self.queuer(entry).await? else {
                return Ok(false);
            };
            let checks = self.candidate_checks(&a, m, entry, commit).await?;
            if checks.requirements.iter().any(|r| r.state != "met") {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `on` with what an entry adds, as whoever has added it.
    async fn build_member(&self, member: &Member<'_>, on: &ObjectId) -> Result<Part> {
        let Member { entry, m } = member;
        let (subject, a) = self.queuer(entry).await?.ok_or(ServiceError::Forbidden)?;
        self.build_entry(&subject, (&a, m), entry, on).await
    }

    /// All of these on top of `on`, each on the one before.
    async fn build_members(&self, members: &[Member<'_>], on: &ObjectId) -> Result<Vec<Part>> {
        let (mut parts, mut tip): (Vec<Part>, _) = (Vec::new(), on.clone());
        for member in members {
            let part = self.build_member(member, &tip).await?;
            tip = oid(&part.commit)?;
            parts.push(part);
        }
        Ok(parts)
    }

    /// The target with the changes of all these entries, for one that waits
    /// for independent lines, or for one from before the last landing.
    /// Nobody tests this commit: it only holds what the tested one is built
    /// on.
    async fn build_all(&self, queue: &Queue, ahead: &BTreeSet<usize>) -> Result<ObjectId> {
        let ahead: Vec<usize> = ahead.iter().copied().collect();
        let members = self.members(queue, &ahead).await?;
        let members = members.ok_or(ServiceError::NotFound)?;
        let parts = self.build_members(&members, &queue.head).await?;
        parts
            .last()
            .map_or(Ok(queue.head.clone()), |last| oid(&last.commit))
    }

    async fn build_entry(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        entry: &Entry,
        on: &ObjectId,
    ) -> Result<Part> {
        let message = entry.commit_message.as_deref();
        if matches!(entry.strategy.as_str(), "merge-commit" | "squash") {
            self.scan_message(a, m, &entry.strategy, message).await?;
        }
        let committer = self.identity(subject).await?;
        let ids = self.change_ids(m).await?;
        let head = oid(&entry.head_oid)?;
        let mut signatures = Vec::new();
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        let (commit, rest) = match &prefix {
            Some(p) => {
                self.build_prefix(
                    (a, m),
                    p,
                    (&entry.strategy, on, &oid(&p.head)?, &head),
                    &committer,
                    &ids,
                    message,
                    &mut signatures,
                )
                .await?
            }
            None => {
                let commit = self.build(
                    a,
                    m,
                    (&entry.strategy, on, &head),
                    &committer,
                    &ids,
                    message,
                    &mut signatures,
                );
                (commit.await?, None)
            }
        };
        Ok(Part {
            commit: commit.as_str().to_owned(),
            rest: rest.map(|rest| rest.as_str().to_owned()),
            signatures,
        })
    }

    /// What the required checks say about the commit that's tested for an
    /// entry.
    async fn candidate_checks(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        entry: &Entry,
        commit: &str,
    ) -> Result<crate::statuses::Checks> {
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        self.checks_of_landing(a, m, prefix.as_ref(), commit).await
    }

    /// What to do with a candidate that waits for no other: all of its
    /// entries have to be ready.
    async fn verdict(
        &self,
        members: &[Member<'_>],
        candidate: &Candidate,
        minutes: i32,
    ) -> Result<Verdict> {
        let mut waits = false;
        for (at, member) in members.iter().enumerate() {
            match self.verdict_of(member, candidate, minutes).await? {
                Verdict::Lands => {}
                Verdict::Waits => waits = true,
                Verdict::Leaves(_, why)
                    if members.len() > 1 && matches!(why.reason, "checks" | "timeout") =>
                {
                    return Ok(Verdict::Splits(why));
                }
                Verdict::Leaves(_, why) | Verdict::Splits(why) => {
                    return Ok(Verdict::Leaves(at, why));
                }
            }
        }
        Ok(if waits {
            Verdict::Waits
        } else {
            Verdict::Lands
        })
    }

    /// The same as far as one of the entries is concerned.
    async fn verdict_of(
        &self,
        Member { entry, m }: &Member<'_>,
        candidate: &Candidate,
        minutes: i32,
    ) -> Result<Verdict> {
        let leaves = |reason, why: String| Ok(Verdict::Leaves(0, Left::new(reason, why)));
        let Some((_, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return leaves("no_permission", why.to_owned());
        };
        let reasons = |requirements: &[crate::mr_reviews::Requirement], state: &str| {
            let of = requirements.iter().filter(|r| r.state == state);
            of.map(|r| r.reason.clone()).collect::<Vec<_>>().join(" ")
        };
        let commit = &candidate.commit_oid;
        let checks = self.candidate_checks(&a, m, entry, commit).await?;
        if checks.has_failed {
            return leaves("checks", reasons(&checks.requirements, "unmet"));
        }
        let prefix = match entry.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        let mb = self.mr_mergeability_upto(&a, m, prefix.as_ref()).await?;
        let unmet = reasons(&mb.requirements, "unmet");
        if !unmet.is_empty() {
            return leaves("requirements", unmet);
        }
        if mb.mergeable && checks.requirements.iter().all(|r| r.state == "met") {
            return Ok(Verdict::Lands);
        }
        let waited = time::OffsetDateTime::now_utc() - candidate.created_at;
        if waited > time::Duration::minutes(minutes.into()) {
            let open = checks.requirements.iter().filter(|r| r.state != "met");
            let open = open
                .map(|r| r.reason.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let why = format!("There was no result after {minutes} minutes. {open}");
            return leaves("timeout", why);
        }
        Ok(Verdict::Waits)
    }

    /// What lands for a candidate that was built on another commit than the
    /// branch points to now, since other lanes have moved it. `None` if it
    /// has to be tested again.
    async fn rebuild(
        &self,
        queue: &Queue,
        members: &[Member<'_>],
        candidate: &Candidate,
        (lanes, known): (&[&Lanes], &Known),
    ) -> Result<Option<Lands>> {
        let parts = match self.build_members(members, &queue.head).await {
            Ok(parts) => parts,
            Err(e) => {
                refusal(e)?;
                return Ok(None);
            }
        };
        let Some(last) = parts.last() else {
            return Ok(None);
        };
        let commits = (candidate, &oid(&last.commit)?);
        let is_same = self.differs_only_elsewhere(queue.repo, commits, lanes, known);
        if !is_same.await? {
            return Ok(None);
        }
        let line = (queue.landings.as_slice(), queue.head.as_str());
        Ok(Some(Lands {
            base: queue.head.clone(),
            parts,
            tested: Some(self.tested_as(candidate, line).await?),
        }))
    }

    /// Lands what was tested. Returns which of the entries can't land and
    /// why, if that isn't only because the target has moved.
    async fn land_candidate(
        &self,
        queue: &Queue,
        members: &[Member<'_>],
        candidate: &Candidate,
        lanes: (&[&Lanes], &Known),
    ) -> Result<Option<(usize, Left)>> {
        let lands = if candidate.base_oid == queue.head.as_str() {
            Lands::of(candidate)?
        } else {
            let rebuilt = self.rebuild(queue, members, candidate, lanes).await?;
            let Some(rebuilt) = rebuilt else {
                self.drop_candidates(queue.repo, vec![candidate.clone()])
                    .await?;
                return Ok(None);
            };
            rebuilt
        };
        let [Member { entry, m }] = members else {
            return self.land_batch(queue, members, candidate, lands).await;
        };
        let Some((subject, a)) = self.queuer(entry).await? else {
            let why = "Whoever added it can't merge it anymore.";
            return Ok(Some((0, Left::new("no_permission", why))));
        };
        let built = Built::of(candidate.id, lands)?;
        let merged = self
            .merge_one(&subject, (a, m.clone()), &input_of(entry), Some(&built))
            .await;
        match merged {
            Ok(merged) => {
                // Its runs go on: what they find is about the branch now.
                self.remove_candidate_refs(queue.repo, candidate).await;
                self.tell_landed(&merged, entry).await;
                Ok(None)
            }
            // The next step builds it again, or finds that it has gone.
            Err(ServiceError::Conflict(c)) if is_outdated(c.code) => Ok(None),
            Err(e) => Ok(Some((0, Left::new("requirements", refusal(e)?)))),
        }
    }

    pub(crate) async fn tell_landed(&self, m: &MergeRequest, entry: &Entry) {
        let setter = UserId::from_uuid(entry.added_by);
        let outcome = format!("It landed on {}.", entry.target_branch);
        self.notify_mr(None, m, MrActivity::AutoMerge { setter, outcome })
            .await;
    }
}

/// How whoever has added an entry wants it to land.
pub(crate) fn input_of(entry: &Entry) -> MergeInput {
    MergeInput {
        strategy: Some(entry.strategy.clone()),
        expected_head_oid: entry.head_oid.clone(),
        commit_message: entry.commit_message.clone(),
        delete_source: entry.delete_source,
        upto_change: entry.upto_change.clone(),
    }
}

/// Whether a refusal only says that the queue isn't what a step has read.
pub(crate) const fn is_outdated(code: ConflictCode) -> bool {
    matches!(
        code,
        ConflictCode::RefMoved | ConflictCode::NotOpen | ConflictCode::MergeQueue
    )
}

/// Why an entry can't stay, whatever its checks say.
fn no_longer_valid(entry: &Entry, m: &MergeRequest) -> Option<Left> {
    if m.state != "open" {
        return Some(Left::closed());
    }
    if m.target_branch != entry.target_branch {
        return Some(Left::new("target", "It goes into another branch now."));
    }
    // The transaction of a push takes it out, so this is only a safeguard.
    if m.head_oid.as_deref() != Some(entry.head_oid.as_str()) {
        return Some(Left::new("push", "There's a new revision."));
    }
    None
}
