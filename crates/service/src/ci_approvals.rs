// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! People approve CI runs with code that nobody has vouched for. Such a run
//! still gets no secrets: the approval is about using the runners.

use slath_core::authz::{Action, Subject, UserKind};
use slath_db::ci_approvals::{self as db, Approval};
use slath_db::merge_requests::MergeRequest;

use crate::Services;
use crate::ci_run_access::RunDetails;
use crate::ci_runs::{Trigger, continue_later};
use crate::ci_trust::Trust;
use crate::error::{Result, ServiceError};

impl Services {
    /// Approves the code of a run, and with it every run of the same commit
    /// that waits. Another commit needs an approval of its own. A run that
    /// doesn't wait stays as it is, so it does no harm if two approve it.
    pub async fn approve_ci_run(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        number: i32,
    ) -> Result<RunDetails> {
        let action = Action::CiApproveExternalRun;
        let a = self.repo_access(subject, ns, repo, action).await?;
        let Subject::User { id: by, kind, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        if *kind != UserKind::Human {
            return Err(ServiceError::Forbidden);
        }
        let run = self.ci_run(subject, (ns, repo), number).await?.run;
        if run.state == "awaiting_approval" {
            let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
            let approved = db::approve(&mut *tx, a.repo.id, &run.commit_oid, *by).await?;
            for (id, _) in &approved {
                continue_later(&mut tx, *id).await?;
            }
            tx.commit().await.map_err(ServiceError::internal)?;
            let mut numbers: Vec<i32> = approved.iter().map(|(_, number)| *number).collect();
            numbers.sort_unstable();
            // Somebody else may have been faster.
            if !numbers.is_empty() {
                let what = serde_json::json!({"commit": run.commit_oid, "runs": numbers});
                let target = crate::audit::Target::repo(*a.repo.id.as_uuid());
                self.audit(subject, "ci.approve", target, what).await;
            }
        }
        self.ci_run(subject, (ns, repo), number).await
    }

    /// The approval that a new run of a commit already has.
    pub(crate) async fn approval_of(&self, trigger: &Trigger<'_>) -> Result<Option<Approval>> {
        if trigger.trust == Trust::Trusted {
            return Ok(None);
        }
        let commit = trigger.commit.as_str();
        Ok(db::of_commit(&self.pool, trigger.repo.id, commit).await?)
    }

    /// Runs that wait for approval of an older revision never get it, so
    /// they stop asking for it.
    pub(crate) async fn drop_outdated_runs(&self, m: &MergeRequest, revision: i32) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        for run in db::outdated(&mut *tx, m.id, revision).await? {
            slath_db::ci_runs::finish(&mut tx, run, "cancelled", None).await?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        Ok(())
    }
}
