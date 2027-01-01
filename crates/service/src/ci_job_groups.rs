// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs of CI runs with a concurrency group take turns, whichever run they
//! belong to. A job of its own decides about a group, so that no transaction
//! that holds a run ever waits for another run.

use slath_ci::group::{Member, take_turns};
use slath_core::ids::RunId;
use slath_db::ci_job_groups::{self as db, Group};
use slath_db::jobs::{LeasedJob, NewJob};
use slath_db::worker::JobError;

use crate::Services;
use crate::ci_runs::continue_later;
use crate::error::{Result, ServiceError};

/// Decides whose turn it is in a group.
pub const WORKFLOW_GROUP: &str = "workflow.group";

/// Has the groups of a run's jobs looked at in which some job waits: one may
/// have arrived, or have made room.
pub(crate) async fn look_later(tx: &mut sqlx::PgConnection, run: RunId) -> Result<()> {
    for group in db::with_waiting(&mut *tx, run).await? {
        let payload = serde_json::json!({
            "repo_id": group.repo_id.to_string(),
            "trust": group.trust,
            "group": group.name,
        });
        let job = NewJob::new("default", WORKFLOW_GROUP, payload);
        slath_db::jobs::enqueue(&mut *tx, &job).await?;
    }
    Ok(())
}

impl Services {
    /// The `workflow.group` job.
    pub(crate) async fn run_workflow_group(
        &self,
        job: &LeasedJob,
    ) -> std::result::Result<(), JobError> {
        let text = |key| job.payload.get(key).and_then(serde_json::Value::as_str);
        let repo = text("repo_id").and_then(|id| id.parse().ok());
        let (Some(repo_id), Some(trust), Some(name)) = (repo, text("trust"), text("group")) else {
            return Err(JobError::Permanent("the payload isn’t valid".to_owned()));
        };
        let group = Group {
            repo_id,
            trust: trust.to_owned(),
            name: name.to_owned(),
        };
        self.look_at_group(&group)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))
    }

    async fn look_at_group(&self, group: &Group) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let jobs = db::lock(&mut tx, group).await?;
        let members: Vec<_> = jobs
            .iter()
            .map(|job| Member {
                id: job.id,
                run: (job.triggered_at, job.run_number),
                has_turn: job.state != "waiting",
                is_stopping: job.is_stopping,
                cancel_in_progress: job.cancel_in_progress,
            })
            .collect();
        let turns = take_turns(&members);
        if let Some(next) = turns.next {
            db::give_turn(&mut tx, next).await?;
        }
        if !turns.stopped.is_empty() {
            db::stop(&mut tx, &turns.stopped).await?;
            // Their runs go on without them, and if one was only queued,
            // the group is free now.
            let stopped = jobs.iter().filter(|job| turns.stopped.contains(&job.id));
            let mut runs: Vec<RunId> = stopped.map(|job| job.run_id).collect();
            runs.dedup();
            for run in runs {
                continue_later(&mut tx, run).await?;
            }
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        self.ci_news.spread();
        Ok(())
    }
}
