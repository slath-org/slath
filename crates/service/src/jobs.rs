// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background job handlers and periodic maintenance.

use slath_core::authz::RepoState;
use slath_core::ids::RepoId;
use slath_db::jobs::LeasedJob;
use slath_db::worker::{JobError, WorkerPool};
use time::OffsetDateTime;

use crate::Services;

/// Moves a deleted repository's directory into the trash.
pub const REPO_TRASH: &str = "repo.trash";
/// Follow-up work after refs changed (webhooks, merge requests, CI later).
pub const REF_UPDATED: &str = "ref.updated";
/// `git gc` and size accounting for one repository.
pub const REPO_MAINTENANCE: &str = "repo.maintenance";

/// Pushes after which a repository is maintained without waiting a day.
pub const MAINTENANCE_PUSHES: i32 = 50;

fn repo_id(job: &LeasedJob) -> Result<RepoId, JobError> {
    job.payload
        .get("repo_id")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| JobError::Permanent("payload has no valid repo_id".to_owned()))
}

impl Services {
    /// Registers every job handler on the worker pool.
    #[must_use]
    pub fn register_jobs(&self, pool: WorkerPool) -> WorkerPool {
        let s = self.clone();
        pool.handle(REPO_TRASH, move |job: LeasedJob| {
            let s = s.clone();
            async move { s.trash_repo(repo_id(&job)?).await }
        })
        .handle(REF_UPDATED, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_ref_updated(&job).await }
            }
        })
        .handle(crate::ci_runs::WORKFLOW_TRIGGER, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_workflow_trigger(&job).await }
            }
        })
        .handle(crate::ci_runs::WORKFLOW_CONTINUE, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_workflow_continue(&job).await }
            }
        })
        .handle(crate::ci_job_groups::WORKFLOW_GROUP, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_workflow_group(&job).await }
            }
        })
        .handle(crate::merge_requests::MR_SYNC, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_mr_sync(&job).await }
            }
        })
        .handle(crate::auto_merge::MR_AUTO_MERGE, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_auto_merge(&job).await }
            }
        })
        .handle(crate::merge_queue::MERGE_QUEUE, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_merge_queue(&job).await }
            }
        })
        .handle(crate::outcomes::MR_OUTCOMES, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_outcomes(&job).await }
            }
        })
        .handle(crate::attention::MR_ATTENTION, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_attention(&job).await }
            }
        })
        .handle(crate::merge_requests::MR_FETCH, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_mr_sync(&job).await }
            }
        })
        .handle(crate::email::EMAIL_SEND, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_email_job(&job).await }
            }
        })
        .handle(crate::webhooks::WEBHOOK_DELIVER, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_webhook_delivery(&job).await }
            }
        })
        .handle(crate::notifications::NOTIFY_FANOUT, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_fanout(&job).await }
            }
        })
        .handle(crate::forks::FORK_ACCESS_REVIEW, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_access_review(&job).await }
            }
        })
        .handle(crate::forks::REPO_FORK, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_fork(&job).await }
            }
        })
        .handle(crate::imports::REPO_IMPORT, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_import(&job).await }
            }
        })
        .handle(crate::tree_last_changes::TREE_LAST_CHANGES, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.run_tree_last_changes(&job).await }
            }
        })
        .handle(REPO_MAINTENANCE, {
            let s = self.clone();
            move |job: LeasedJob| {
                let s = s.clone();
                async move { s.maintain_repo(repo_id(&job)?).await.map(|_| ()) }
            }
        })
    }

    /// The maintenance job for a repository. Its dedupe key includes the
    /// run counter, so at most one job per repository is pending at a time.
    pub(crate) fn maintenance_job(id: RepoId, runs: i32) -> slath_db::jobs::NewJob {
        slath_db::jobs::NewJob::new(
            "default",
            REPO_MAINTENANCE,
            serde_json::json!({"repo_id": id.to_string()}),
        )
        .dedupe_key(format!("{REPO_MAINTENANCE}:{id}:{runs}"))
    }

    /// The maintenance gauges: live repositories by their last run's
    /// result, and the largest of each health signal.
    pub async fn maintenance_gauges(
        &self,
    ) -> Result<(Vec<(String, i64)>, Vec<(String, i64)>), crate::ServiceError> {
        Ok((
            slath_db::repos::maintenance_results(&self.pool).await?,
            slath_db::repos::health_maxima(&self.pool).await?,
        ))
    }

    /// Enqueues maintenance for repositories with pushes whose last run is
    /// more than a day old. Run periodically; returns the number enqueued.
    pub async fn schedule_maintenance(&self) -> Result<usize, crate::ServiceError> {
        let day_ago = OffsetDateTime::now_utc() - time::Duration::days(1);
        let due = slath_db::repos::maintenance_due(&self.pool, day_ago).await?;
        let mut n = 0;
        for (id, runs) in due {
            if slath_db::jobs::enqueue(&self.pool, &Self::maintenance_job(id, runs))
                .await?
                .is_some()
            {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Maintains a repository and records its health and size: the
    /// geometric strategy where Git says it's needed, or a full repack when
    /// one is due. Never overlaps with another run on the same repository
    /// (a lease in the database) or with a push (a lock in the
    /// repository); returns `false` if another run is in progress or
    /// pushes kept running. Git failures are logged, measured, and end the
    /// run, which is retried after the next pushes.
    pub async fn maintain_repo(&self, id: RepoId) -> Result<bool, JobError> {
        let timeout = self.config.limits.repo_maintenance_timeout.get();
        let lease = u32::try_from(timeout.as_secs()).unwrap_or(u32::MAX).max(1);
        let retry = |e: slath_db::DbError| JobError::Retry(e.to_string());
        let Some(counted) = slath_db::repos::take_maintenance_lease(&self.pool, id, lease)
            .await
            .map_err(retry)?
        else {
            return Ok(false);
        };
        let deep = slath_db::repos::deep_repack_due(
            &self.pool,
            id,
            self.config.maintenance.deep_repack_days,
        )
        .await
        .map_err(retry)?;
        let path = self.repo_path(id);
        tracing::info!(repo = %id, deep, "repository maintenance started");
        let started = std::time::Instant::now();
        // Pushes finish within their idle timeout; new ones wait meanwhile.
        let wait = std::time::Duration::from_secs(60);
        use slath_git::storage::Maintained;
        let outcome = slath_git::storage::maintain(&self.runner, &path, deep, timeout, wait).await;
        let result = match &outcome {
            Ok(Maintained::NotNeeded) => "not_needed",
            Ok(Maintained::Busy) => "busy",
            Ok(Maintained::Ran) => "ran",
            Ok(Maintained::Deep) => "deep",
            Err(_) => "failed",
        };
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match &outcome {
            Ok(_) => tracing::info!(repo = %id, result, ms, "repository maintenance finished"),
            Err(e) => tracing::warn!(error = %e, repo = %id, ms, "repository maintenance failed"),
        }
        let health = self.health_record(id, &path, result, ms).await;
        if matches!(outcome, Ok(Maintained::Busy)) {
            slath_db::repos::skip_maintenance(&self.pool, id, &health)
                .await
                .map_err(retry)?;
            return Ok(false);
        }
        let size = match slath_git::storage::disk_usage(&self.runner, &path).await {
            Ok(b) => Some(i64::try_from(b).unwrap_or(i64::MAX)),
            Err(e) => {
                tracing::warn!(error = %e, repo = %id, "measuring the repository failed");
                None
            }
        };
        let deep_done = matches!(outcome, Ok(Maintained::Deep));
        slath_db::repos::finish_maintenance(&self.pool, id, (counted, deep_done), size, &health)
            .await
            .map_err(retry)?;
        Ok(true)
    }

    /// The health record of a run: the object store as measured, with the
    /// run's result and duration (`ms`).
    async fn health_record(
        &self,
        id: RepoId,
        path: &std::path::Path,
        result: &str,
        ms: u64,
    ) -> serde_json::Value {
        let mut health = match slath_git::storage::health(&self.runner, path).await {
            Ok(h) => serde_json::to_value(h).unwrap_or_else(|_| serde_json::json!({})),
            Err(e) => {
                tracing::warn!(error = %e, repo = %id, "measuring the repository's health failed");
                serde_json::json!({})
            }
        };
        if let Some(o) = health.as_object_mut() {
            o.insert("result".into(), result.into());
            o.insert("duration_ms".into(), ms.into());
            o.insert(
                "measured_at".into(),
                time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default()
                    .into(),
            );
        }
        health
    }

    async fn trash_repo(&self, id: RepoId) -> Result<(), JobError> {
        let retry = |e: &dyn std::fmt::Display| JobError::Retry(e.to_string());
        let live = self.repo_path(id);
        let trash = self.trash_path(id);
        // Held, so that nobody restores it while its data moves.
        let mut tx = self.pool.begin().await.map_err(|e| retry(&e))?;
        let is_deleted = slath_db::repos::lock_in_state(&mut tx, id, RepoState::Deleting);
        if !is_deleted.await.map_err(|e| retry(&e))? || !live.exists() {
            return Ok(());
        }
        if let Some(p) = trash.parent() {
            tokio::fs::create_dir_all(p).await.map_err(|e| retry(&e))?;
        }
        tokio::fs::rename(&live, &trash)
            .await
            .map_err(|e| retry(&e))
    }

    /// Deletes stored idempotency results older than their 24 hours, so a
    /// response body doesn't outlive the window in which it can be replayed.
    /// Run periodically.
    pub async fn purge_idempotency_keys(&self) -> Result<u64, crate::ServiceError> {
        Ok(slath_db::idempotency::purge(&self.pool).await?)
    }

    /// Purges repositories whose trash retention has passed, and forks that
    /// have been locked for as long. Run periodically. One that fails doesn't
    /// keep the others.
    pub async fn purge_deleted_repos(&self) -> Result<usize, crate::ServiceError> {
        let days = i64::from(self.config.maintenance.deleted_repo_days);
        let cutoff = OffsetDateTime::now_utc() - time::Duration::days(days);
        let mut purged = 0;
        for id in slath_db::repos::deleted_before(&self.pool, cutoff).await? {
            match self.purge_repo(id, cutoff).await {
                Ok(is_gone) => purged += usize::from(is_gone),
                Err(e) => tracing::warn!(error = %e, repo = %id, "purging a repository failed"),
            }
        }
        Ok(purged)
    }

    /// `false` if somebody got it back in the meantime.
    async fn purge_repo(
        &self,
        id: RepoId,
        cutoff: OffsetDateTime,
    ) -> Result<bool, crate::ServiceError> {
        let internal = crate::ServiceError::internal;
        let mut tx = self.pool.begin().await.map_err(internal)?;
        if !slath_db::repos::lock_expired(&mut tx, id, cutoff).await? {
            return Ok(false);
        }
        for p in [self.trash_path(id), self.repo_path(id)] {
            if p.exists() {
                tokio::fs::remove_dir_all(&p)
                    .await
                    .map_err(crate::ServiceError::internal)?;
            }
        }
        slath_db::repos::purge(&mut *tx, id).await?;
        tx.commit().await.map_err(internal)?;
        Ok(true)
    }
}
