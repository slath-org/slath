// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Batches of the [merge queue](crate::merge_queue): when more changes wait
//! than can be tested at once, several are tested as one commit, and land
//! together. If that fails, the queue tests smaller parts at the same time
//! until it has found the one that breaks it.

use std::collections::BTreeSet;

use slath_core::authz::Subject;
use slath_core::ids::UserId;
use slath_db::merge_queue::{self as db, Candidate};
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::refs::RefUpdateError;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::merge::Checked;
use crate::merge_queue::Left;
use crate::merge_queue_steps::{
    Lands, Member, Queue, Turn, input_of, is_outdated, note_tested, oid, refusal,
};
use crate::repos::RepoAccess;

/// How the entries of a failed batch are tested again: the first half, half
/// of the rest, and so on. All parts are tested at once, each on the one
/// before, so one round says in which of them the cause is.
fn parts(entries: usize) -> Vec<usize> {
    let (mut parts, mut rest) = (Vec::new(), entries);
    while rest > 0 {
        parts.push(rest.div_ceil(2));
        rest /= 2;
    }
    parts
}

impl Queue {
    /// The entries that are tested as one commit with the one whose turn it
    /// is, which is the first: at most `most` that wait for the same ones,
    /// and for each other.
    pub(crate) fn batch(&self, turn: &Turn<'_>, most: usize) -> Vec<usize> {
        let first = &self.entries[turn.at];
        let mut batch = vec![turn.at];
        // The rest of a stack is written anew when a part of it lands.
        if most <= 1 || first.upto_change.is_some() {
            return batch;
        }
        let mut line = turn.line.clone();
        line.push(turn.at, turn.lanes[turn.at].clone(), turn.ahead.clone());
        let mut expected: BTreeSet<usize> = turn.ahead.clone();
        expected.insert(turn.at);
        for (at, next) in self.entries.iter().enumerate().skip(turn.at + 1) {
            if batch.len() >= most {
                break;
            }
            let ahead = line.ahead_of(&turn.lanes[at]);
            if ahead == expected && next.part == first.part && next.upto_change.is_none() {
                batch.push(at);
                expected.insert(at);
            }
            line.push(at, turn.lanes[at].clone(), ahead);
        }
        batch
    }

    /// How many entries the next commit should hold: so many that all who
    /// wait in this line are tested, if the rule allows it. While there's
    /// room for each, that's one.
    pub(crate) fn size(&self, turn: &Turn<'_>) -> usize {
        if self.entries[turn.at].part.is_some() {
            return self.entries.len();
        }
        if self.rule.batch <= 1 {
            return 1;
        }
        let waiting = self.batch(turn, self.entries.len()).len();
        waiting.div_ceil(turn.room.max(1)).min(self.rule.batch)
    }

    /// Whether a candidate that starts with the entry whose turn it is still
    /// holds what would be tested together.
    pub(crate) fn is_whole(&self, turn: &Turn<'_>, candidate: &Candidate) -> bool {
        let batch = self.batch(turn, candidate.places.len()).into_iter();
        batch
            .map(|at| self.entries[at].place)
            .eq(candidate.places.iter().copied())
    }
}

/// An entry of a batch that may land.
struct Ready {
    subject: Subject,
    a: RepoAccess,
    checked: Checked,
    ids: std::collections::HashMap<String, String>,
}

impl Services {
    /// Has the entries of a candidate that failed tested in smaller parts.
    pub(crate) async fn split_batch(
        &self,
        queue: &Queue,
        candidate: &Candidate,
        why: &Left,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let mut from = 0;
        for size in parts(candidate.mr_ids.len()) {
            let part = &candidate.mr_ids[from..from + size];
            db::set_part(&mut *tx, part, candidate.places[from]).await?;
            from += size;
        }
        db::end_candidates(&mut *tx, &[candidate.id], "failed", Some(&why.detail)).await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        self.clean_up(queue.repo, std::slice::from_ref(candidate))
            .await;
        Ok(())
    }

    /// Whether an entry may land, or why not.
    async fn ready(&self, Member { entry, m }: &Member<'_>) -> Result<Ready> {
        let (subject, a) = self.queuer(entry).await?.ok_or(ServiceError::Forbidden)?;
        let checked = self
            .check_merge(&subject, (&a, m), &input_of(entry))
            .await?;
        Ok(Ready {
            ids: self.change_ids(m).await?,
            subject,
            a,
            checked,
        })
    }

    /// Lands a batch: the branch moves once, to the commit that was tested,
    /// and all of its entries are merged, or none. Returns which of them
    /// can't land and why, if it isn't only that the queue has changed.
    pub(crate) async fn land_batch(
        &self,
        queue: &Queue,
        members: &[Member<'_>],
        candidate: &Candidate,
        lands: Lands,
    ) -> Result<Option<(usize, Left)>> {
        let mut ready = Vec::with_capacity(members.len());
        for (at, member) in members.iter().enumerate() {
            match self.ready(member).await {
                Ok(one) => ready.push(one),
                Err(ServiceError::Conflict(c)) if is_outdated(c.code) => return Ok(None),
                Err(e) => {
                    let reason = match e {
                        ServiceError::Forbidden => "no_permission",
                        _ => "requirements",
                    };
                    return Ok(Some((at, Left::new(reason, refusal(e)?))));
                }
            }
        }
        let commits = lands.parts.iter().map(|part| oid(&part.commit));
        let commits: Vec<ObjectId> = commits.collect::<Result<_>>()?;
        let Some(tip) = commits.last().filter(|_| commits.len() == members.len()) else {
            return Err(ServiceError::internal("the candidate misses an entry"));
        };
        let branch = members[0].entry.target_branch.as_str();
        let target = RefName::branch(branch.as_bytes()).map_err(ServiceError::internal)?;
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, queue.repo, branch).await?;
        // Whoever has left or pushed meanwhile doesn't land.
        for Member { m, .. } in members {
            slath_db::merge_requests::lock(&mut *tx, m.id).await?;
            let now = slath_db::merge_requests::get_by_id(&mut *tx, m.id).await?;
            let is_same = now.is_some_and(|now| now.state == "open" && now.head_oid == m.head_oid);
            if !is_same || db::take(&mut *tx, m.id).await?.is_none() {
                return Ok(None);
            }
        }
        let dir = self.repo_path(queue.repo);
        let moved =
            slath_git::refs::update_cas(&self.runner, &dir, &target, Some(tip), Some(&lands.base));
        match moved.await {
            Ok(()) => {}
            Err(RefUpdateError::Conflict { .. }) => return Ok(None),
            Err(e) => return Err(ServiceError::internal(e)),
        }
        db::land(&mut *tx, candidate.id, (lands.base.as_str(), tip.as_str())).await?;
        let numbers: Vec<i32> = members.iter().map(|member| member.m.number).collect();
        let tested = (lands.tested.as_ref(), tip.as_str());
        let mut before = &lands.base;
        for (at, (Member { m, .. }, one)) in members.iter().zip(&ready).enumerate() {
            let (user, wrote) = (one.checked.user, (&one.ids, &*lands.parts[at].signatures));
            let moves = (before, &commits[at]);
            let mut detail = Self::record_merge(&mut tx, m, &one.checked, wrote, moves).await?;
            note_tested(&mut tx, (m, user), tested, &numbers, &mut detail).await?;
            Self::record_merged(&mut tx, m, user, &detail).await?;
            before = &commits[at];
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        let update = slath_git::ipc::RefUpdate {
            name: target.as_bytes().to_vec(),
            old: lands.base.as_str().to_owned(),
            new: tip.as_str().to_owned(),
        };
        let last = members
            .last()
            .map(|last| UserId::from_uuid(last.entry.added_by));
        self.record_push(queue.repo, last, slath_db::refs::Cause::Vouched, &[update])
            .await?;
        // Its runs go on: what they find is about the branch now.
        self.remove_candidate_refs(queue.repo, candidate).await;
        for (at, (Member { entry, m }, one)) in members.iter().zip(&ready).enumerate() {
            let (who, landed) = ((&one.a, m), &commits[at]);
            self.after_merge(&one.subject, who, &one.checked, &input_of(entry), landed)
                .await;
            self.tell_landed(m, entry).await;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use slath_core::lanes::{Lanes, Line};
    use slath_db::merge_queue::Entry;
    use uuid::Uuid;

    use super::*;
    use crate::merge_queue_lanes::Rule;

    fn entry(place: i64) -> Entry {
        Entry {
            mr_id: Uuid::from_u128(place.unsigned_abs().into()),
            repo_id: Uuid::nil(),
            target_branch: "main".to_owned(),
            place,
            added_by: Uuid::nil(),
            added_at: time::OffsetDateTime::UNIX_EPOCH,
            head_oid: "a".repeat(40),
            strategy: "merge-commit".to_owned(),
            commit_message: None,
            delete_source: None,
            upto_change: None,
            waits_for: None,
            refused_on: None,
            folders: None,
            plan: None,
            part: None,
        }
    }

    fn queue(entries: Vec<Entry>, batch: usize) -> Queue {
        Queue {
            repo: slath_core::ids::RepoId::from_uuid(Uuid::nil()),
            head: ObjectId::parse("b".repeat(40)).unwrap(),
            rule: Rule {
                batch,
                ..Rule::default()
            },
            entries,
            open: Vec::new(),
            landings: Vec::new(),
        }
    }

    /// The batch and the size for the first entry, with `room` for so many
    /// commits.
    fn first(queue: &Queue, lanes: &[Lanes], room: usize) -> (Vec<usize>, usize) {
        let (line, ahead) = (Line::default(), BTreeSet::new());
        let turn = Turn {
            at: 0,
            lanes,
            line: &line,
            ahead: &ahead,
            room,
        };
        let size = queue.size(&turn);
        (queue.batch(&turn, size), size)
    }

    #[test]
    fn conf_review_30_a_failed_batch_is_halved_down_to_one() {
        assert_eq!(parts(8), [4, 2, 1, 1]);
        assert_eq!(parts(20), [10, 5, 3, 1, 1]);
        assert_eq!(parts(5), [3, 1, 1]);
        assert_eq!(parts(3), [2, 1]);
        assert_eq!(parts(2), [1, 1]);
        for n in 1..=20 {
            assert_eq!(parts(n).iter().sum::<usize>(), n);
            assert!(n == 1 || parts(n)[0] < n);
        }
    }

    #[test]
    fn conf_review_30_a_batch_is_as_large_as_it_has_to_be() {
        let of = |entries: i64, batch, room| {
            let queue = queue((1..=entries).map(entry).collect(), batch);
            let lanes = vec![Lanes::all(); queue.entries.len()];
            first(&queue, &lanes, room).1
        };
        // There's room for each.
        assert_eq!(of(3, 8, 5), 1);
        assert_eq!(of(5, 8, 5), 1);
        // One of two commits has to hold three of them.
        assert_eq!(of(5, 8, 2), 3);
        assert_eq!(of(30, 8, 1), 8);
        // Switched off.
        assert_eq!(of(30, 1, 1), 1);
    }

    #[test]
    fn conf_review_30_only_those_that_wait_for_each_other_are_a_batch() {
        let web = |names: &[&str]| Lanes {
            all: false,
            projects: names.iter().map(|&n| n.to_owned()).collect(),
            targets: BTreeSet::new(),
        };
        let lanes = [
            web(&["web"]),
            web(&["api"]),
            web(&["web"]),
            web(&["web", "api"]),
        ];
        let mut q = queue((1..=4).map(entry).collect(), 8);
        // The last one waits for the second, too, which isn't part of it.
        assert_eq!(first(&q, &lanes, 1).0, [0, 2]);

        // Parts of a failed batch stay apart from others, and whole.
        let all = vec![Lanes::all(); 4];
        q.entries[0].part = Some(1);
        q.entries[1].part = Some(1);
        assert_eq!(first(&q, &all, 5).0, [0, 1]);

        // A part of a stack lands on its own.
        let mut q = queue((1..=4).map(entry).collect(), 8);
        q.entries[2].upto_change = Some("abc".to_owned());
        assert_eq!(first(&q, &all, 1).0, [0, 1]);
        q.entries[0].upto_change = Some("abc".to_owned());
        assert_eq!(first(&q, &all, 1).0, [0]);
    }
}
