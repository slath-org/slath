// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What became of what landed: after each update of a branch, Slath looks
//! whether it undoes something that landed there. Only Git's history counts,
//! and nobody's word. It shows whether a review tier asks for enough, and
//! never holds anything up.

use slath_core::ids::{RepoId, UserId};
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::landing_outcomes::{self as db, Outcome};
use slath_db::worker::JobError;
use slath_git::ipc::RefUpdate;
use slath_git::{ObjectId, aftermath};
use uuid::Uuid;

use crate::Services;
use crate::error::{Result, ServiceError};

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

impl Services {
    /// For how many days a change of lines that have landed is an outcome.
    pub(crate) fn outcome_window(&self) -> i32 {
        i32::try_from(self.config.maintenance.outcome_days).unwrap_or(i32::MAX)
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
            return Err(JobError::Permanent("the payload isn't valid".to_owned()));
        };
        let note = async {
            let Some((pusher, updates)) = slath_db::refs::push_updates(&self.pool, push).await?
            else {
                return Ok(());
            };
            for (branch, u) in moved(&updates) {
                let step = (oid(&u.old)?, oid(&u.new)?);
                self.note_undone((repo, branch), pusher, &step).await?;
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
