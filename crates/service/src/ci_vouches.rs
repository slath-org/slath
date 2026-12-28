// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Run trusted": a person vouches for a commit of a merge request, so that
//! CI runs it as if they had pushed it. Some jobs need that, since the
//! machines for them take no code from outside.
//!
//! It hands over secrets, which an approval doesn't. So it's only possible
//! for a revision that somebody has reviewed, and counts for its head and
//! the runs of its merge request, nothing else.

use slath_core::authz::{Action, Subject};
use slath_core::ids::{MergeRequestId, UserId};
use slath_db::ci_attempts::{self as attempts, NEWEST, NewAttempt};
use slath_db::ci_runs::{self, Run};
use slath_db::ci_vouches as db;
use slath_db::merge_requests::MergeRequest;
use slath_db::repos::Repo;
use slath_db::statuses::{CiStatus, report_ci};

use crate::accountable::person;
use crate::audit::Target;
use crate::ci_again::{Again, failed, no_more, owned, refresh};
use crate::ci_runs::{continue_later, end, settle_jobs};
use crate::conflicts::{head_moved, no_revision, not_open};
use crate::error::{Result, ServiceError};
use crate::{ConflictCode, Services};

/// Why the jobs end that no runner has when a run changes sides.
const STOPPED: &str = "It runs in the next attempt, which is trusted.";

/// A person's word for the commit of a run, with what a trusted run reads.
pub(crate) struct Vouch {
    by: UserId,
    actor: String,
    variables: Vec<(String, String)>,
}

impl Services {
    /// Lets CI run the head of a merge request as trusted. `expected` is the
    /// head that the person has seen. Returns the numbers of the runs that
    /// go on as trusted.
    pub async fn run_trusted(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        expected: &str,
    ) -> Result<Vec<i32>> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let by = person(subject)?;
        if !a.can(subject, Action::CiRunTrusted) {
            return Err(ServiceError::Forbidden);
        }
        if !self.config.ci.enabled {
            let why = "CI is switched off on this instance.";
            return Err(ServiceError::conflict(why.to_owned()));
        }
        if m.state != "open" {
            return Err(not_open(&m));
        }
        let head = m.head_oid.as_deref().ok_or_else(no_revision)?;
        if head != expected {
            return Err(head_moved(&m, expected));
        }
        if !self.is_reviewed(&a.repo, &m).await? {
            return Err(ServiceError::coded(
                ConflictCode::NotReviewed,
                "Nobody with write access has reviewed this revision yet.",
            ));
        }
        let runs = db::external_runs(&self.pool, m.id, head).await?;
        let most = self.config.limits.ci_attempts_per_run;
        let has_left = |attempt: i32| usize::try_from(attempt).is_ok_and(|attempt| attempt < most);
        if !runs.is_empty() && !runs.iter().any(|(_, _, attempt)| has_left(*attempt)) {
            return Err(ServiceError::conflict(no_more(most)));
        }
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let before = db::of_commit(&mut *tx, m.id, head).await?;
        db::add(&mut *tx, (m.id, m.revisions), head, by).await?;
        for (run, ..) in &runs {
            continue_later(&mut tx, *run).await?;
        }
        let numbers: Vec<i32> = runs.into_iter().map(|(_, number, _)| number).collect();
        // Twice in a row says nothing new.
        let is_new = before != Some(by) || !numbers.is_empty();
        if is_new {
            slath_db::issues::insert_event(
                &mut *tx,
                m.repo_id,
                "merge_request",
                *m.id.as_uuid(),
                Some(by),
                "ci_run_trusted",
                &serde_json::json!({"revision": m.revisions}),
            )
            .await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        if is_new {
            let target = Target::new("merge_request", Some(*m.id.as_uuid()));
            let target = target.in_repo(*a.repo.id.as_uuid());
            let what = serde_json::json!({
                "commit": head, "revision": m.revisions, "runs": numbers,
            });
            self.audit(subject, "ci.run_trusted", target, what).await;
        }
        Ok(numbers)
    }

    /// Whether someone who may write, and isn't the author, has reviewed the
    /// newest revision without asking for changes.
    pub(crate) async fn is_reviewed(&self, repo: &Repo, m: &MergeRequest) -> Result<bool> {
        for person in db::reviewers(&self.pool, m.id, m.revisions).await? {
            if !self.standing(repo, vec![person]).await?.is_external() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The person who vouches for a commit of a merge request, if they still
    /// may write.
    pub(crate) async fn vouched_for(
        &self,
        repo: &Repo,
        mr: MergeRequestId,
        commit: &str,
    ) -> Result<Option<UserId>> {
        let Some(by) = db::of_commit(&self.pool, mr, commit).await? else {
            return Ok(None);
        };
        let standing = self.standing(repo, vec![by]).await?;
        Ok((!standing.is_external()).then_some(by))
    }

    /// The word that makes an external run trusted, if somebody has given
    /// it. This takes more connections, so not while the run is held.
    pub(crate) async fn vouch_for(&self, run: &ci_runs::Open) -> Result<Option<Vouch>> {
        let (true, Some(mr)) = (run.is_external, run.mr) else {
            return Ok(None);
        };
        let Some(repo) = slath_db::repos::get(&self.pool, run.repo_id).await? else {
            return Ok(None);
        };
        let Some(by) = self.vouched_for(&repo, mr, &run.commit_oid).await? else {
            return Ok(None);
        };
        Ok(Some(Vouch {
            by,
            actor: self.ci_actor(Some(by)).await?,
            variables: slath_db::ci_values::variables_for(&self.pool, repo.id, false).await?,
        }))
    }

    /// Takes a run that somebody vouches for to the other side. Before its
    /// first job, it just becomes trusted. Later it gets another attempt for
    /// what hasn't passed, since its jobs were made for code from outside.
    /// Returns the statuses that this changed, or nothing if the run goes on
    /// as it is. The caller holds the run and its group.
    pub(crate) async fn change_sides(
        &self,
        tx: &mut sqlx::PgConnection,
        run: &Run,
        vouch: Vouch,
    ) -> Result<Option<Vec<CiStatus>>> {
        if run.trust != "external" || run.cancel_requested_at.is_some() {
            return Ok(None);
        }
        let mut contexts = run.contexts.clone();
        match run.state.as_str() {
            "awaiting_approval" | "waiting" => {
                refresh(&mut contexts, vouch.variables, None);
                db::trust(&mut *tx, run.id, vouch.by, &contexts).await?;
                continue_later(tx, run.id).await?;
                return Ok(Some(Vec::new()));
            }
            "running" => {}
            _ => return Ok(None),
        }
        let most = self.config.limits.ci_attempts_per_run;
        if usize::try_from(run.attempt).unwrap_or(usize::MAX) >= most {
            return Ok(None);
        }
        db::stop_waiting(&mut *tx, run.id, STOPPED).await?;
        settle_jobs(tx, run).await?;
        let reported = report_ci(tx, run.id).await?;
        let jobs = ci_runs::runner_jobs(&mut *tx, run.id).await?;
        if jobs.iter().any(|job| !job.is_finished) {
            // Their end brings it here again.
            return Ok(Some(reported));
        }
        let jobs = ci_runs::job_infos(&mut *tx, run.id, NEWEST).await?;
        let again = failed(jobs.iter());
        if again.keys.is_empty() {
            return Ok(None);
        }
        end(tx, run, "cancelled", None).await?;
        refresh(&mut contexts, vouch.variables, Some(vouch.actor));
        let new = NewAttempt {
            by: vouch.by,
            jobs: Again::Failed.name(),
            keys: &owned(again.keys),
            keeping: &owned(again.keeping),
            contexts: &contexts,
            vouched_by: Some(&[vouch.by]),
            isolated_for: None,
            state: "waiting",
        };
        attempts::begin(tx, run.id, &new).await?;
        continue_later(tx, run.id).await?;
        Ok(Some(reported))
    }
}
