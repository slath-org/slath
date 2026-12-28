// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runs on the code before the change of a merge request, with only its
//! tests. Each belongs to the run with the change, and what it shows is a
//! check on that one's commit. On its own commit, which nobody has, it
//! reports nothing.

use serde_json::Value;
use slath_core::ids::{MergeRequestId, RepoId, RunId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;
use crate::ci_runs::{NewFileJob, Open, insert_file_jobs};
use crate::statuses::CiStatus;

#[derive(Debug, Clone)]
pub struct NewWithout<'a> {
    pub trigger_key: &'a str,
    pub commit_oid: &'a str,
    pub contexts: &'a Value,
    /// Why there's nothing to run.
    pub error: Option<&'a str>,
}

/// Creates the run without the change that belongs to `of`, unless this
/// trigger has already done it. It may do what that one may, and counts for
/// the same work order.
pub async fn insert(
    tx: &mut sqlx::PgConnection,
    of: RunId,
    new: &NewWithout<'_>,
    jobs: &[NewFileJob<'_>],
) -> Result<Option<RunId>, DbError> {
    let id = RunId::new();
    let created = sqlx::query_scalar!(
        "WITH next AS (
             UPDATE repositories p SET next_run_number = next_run_number + 1
             FROM workflow_runs h
             WHERE h.id = $2 AND p.id = h.repo_id AND NOT EXISTS (
                 SELECT 1 FROM workflow_runs o WHERE o.repo_id = h.repo_id
                     AND o.trigger_key = $3 AND o.workflow_path = h.workflow_path)
             RETURNING next_run_number - 1 AS number)
         INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, actor_id, mr_id, revision, trust, contexts,
             state, error, triggered_at, approved_by, approved_at, finished_at, vouched_by,
             isolated_for, withheld_secrets, work_order_id, without_change_of)
         SELECT $1, h.repo_id, next.number, $3, h.workflow_path, h.workflow_name,
             h.workflow_blob_oid, $4, h.ref, h.event, h.actor_id, h.mr_id, h.revision, h.trust, $5,
             CASE WHEN $6::text IS NULL THEN 'waiting' ELSE 'error' END, $6, now(), h.approved_by,
             h.approved_at, CASE WHEN $6 IS NOT NULL THEN now() END, h.vouched_by, h.isolated_for,
             h.withheld_secrets, h.work_order_id, h.id
         FROM workflow_runs h, next WHERE h.id = $2
         ON CONFLICT (repo_id, trigger_key, workflow_path) DO NOTHING
         RETURNING id",
        id.as_uuid(),
        of.as_uuid(),
        new.trigger_key,
        new.commit_oid,
        new.contexts,
        new.error
    )
    .fetch_optional(&mut *tx)
    .await?;
    if created.is_none() {
        return Ok(None);
    }
    insert_file_jobs(tx, id, jobs).await?;
    Ok(Some(id))
}

/// The run with the change, if `run` is one without it.
pub async fn with_change(exec: impl PgExecutor<'_>, run: RunId) -> Result<Option<RunId>, DbError> {
    let of = sqlx::query_scalar!(
        "SELECT without_change_of FROM workflow_runs WHERE id = $1",
        run.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(of.flatten().map(RunId::from_uuid))
}

/// A run that has ended, if its workflow asks for its tests.
pub async fn asking(exec: impl PgExecutor<'_>, run: RunId) -> Result<Option<Open>, DbError> {
    let row = sqlx::query!(
        "SELECT repo_id, workflow_blob_oid, concurrency_group, commit_oid, mr_id, trust
         FROM workflow_runs
         WHERE id = $1 AND changed_tests IS NOT NULL AND finished_at IS NOT NULL",
        run.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| Open {
        repo_id: RepoId::from_uuid(r.repo_id),
        workflow_blob_oid: r.workflow_blob_oid,
        concurrency_group: r.concurrency_group,
        commit_oid: r.commit_oid,
        mr: r.mr_id.map(MergeRequestId::from_uuid),
        is_external: r.trust == "external",
        is_without_change: false,
    }))
}

/// A job of a run without the change, as the newest attempt has it.
#[derive(Debug, Clone)]
pub struct WithoutJob {
    pub key: String,
    /// The number of its run.
    pub run: i32,
    pub run_is_over: bool,
    /// Why the run couldn't do anything.
    pub run_error: Option<String>,
    /// Missing if no job for a runner came of it, or not yet.
    pub job: Option<Ran>,
}

#[derive(Debug, Clone)]
pub struct Ran {
    pub position: i32,
    pub has_matrix: bool,
    pub state: String,
    pub is_finished: bool,
    pub message: Option<String>,
    pub steps: Value,
}

/// The jobs of all runs without the change of `run`, those of the newest
/// last.
pub async fn jobs(exec: impl PgExecutor<'_>, run: RunId) -> Result<Vec<WithoutJob>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT f.key, r.number, r.finished_at IS NOT NULL AS "is_over!", r.error,
             j.position AS "position?", j.matrix IS NOT NULL AS "has_matrix!", j.state AS "state?",
             j.finished_at IS NOT NULL AS "is_finished!", j.message, j.steps AS "steps?"
         FROM workflow_runs r
         JOIN workflow_jobs f ON f.run_id = r.id AND f.replaced_in IS NULL
         LEFT JOIN ci_jobs j ON j.run_id = r.id AND j.key = f.key AND j.replaced_in IS NULL
         WHERE r.without_change_of = $1 ORDER BY r.number, j.position"#,
        run.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    let job = rows.into_iter().map(|r| WithoutJob {
        key: r.key,
        run: r.number,
        run_is_over: r.is_over,
        run_error: r.error,
        job: match (r.position, r.state, r.steps) {
            (Some(position), Some(state), Some(steps)) => Some(Ran {
                position,
                has_matrix: r.has_matrix,
                state,
                is_finished: r.is_finished,
                message: r.message,
                steps,
            }),
            _ => None,
        },
    });
    Ok(job.collect())
}

/// Reports checks on the commit of `run`, each with the number of the run
/// that it's about. Returns those that say something new.
pub async fn report(
    exec: impl PgExecutor<'_>,
    run: RunId,
    checks: Vec<(CiStatus, i32)>,
) -> Result<Vec<CiStatus>, DbError> {
    if checks.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = checks.iter().map(|_| Uuid::now_v7()).collect();
    let numbers: Vec<i32> = checks.iter().map(|(_, number)| *number).collect();
    let of = |field: fn(&CiStatus) -> Option<String>| -> Vec<Option<String>> {
        checks.iter().map(|(check, _)| field(check)).collect()
    };
    let changed = sqlx::query_scalar!(
        "INSERT INTO commit_statuses (id, repo_id, commit_oid, context, state, description,
             creator_kind, ci_event, ci_run, ci_job, origin, created_at)
         SELECT s.id, r.repo_id, r.commit_oid, s.context, s.state, s.description, 'ci', r.event,
             s.number, s.job, 'bot', clock_timestamp()
         FROM workflow_runs r
         CROSS JOIN UNNEST($2::uuid[], $3::text[], $4::text[], $5::text[], $6::int[], $7::text[])
             AS s (id, context, state, description, number, job)
         LEFT JOIN LATERAL (
             SELECT o.state, o.description, o.ci_run, o.ci_job FROM commit_statuses o
             WHERE o.repo_id = r.repo_id AND o.commit_oid = r.commit_oid AND o.context = s.context
                 AND o.creator_kind = 'ci' AND o.ci_event = r.event
             ORDER BY o.created_at DESC, o.id DESC LIMIT 1) last ON true
         WHERE r.id = $1 AND (last.state, last.description, last.ci_run, last.ci_job)
             IS DISTINCT FROM (s.state, s.description, s.number, s.job)
         RETURNING context",
        run.as_uuid(),
        &ids,
        &of(|check| Some(check.context.clone())) as &[Option<String>],
        &of(|check| Some(check.state.clone())) as &[Option<String>],
        &of(|check| check.description.clone()) as &[Option<String>],
        &numbers,
        &of(|check| check.job.clone()) as &[Option<String>]
    )
    .fetch_all(exec)
    .await?;
    let checks = checks.into_iter().map(|(check, _)| check);
    Ok(checks
        .filter(|check| changed.contains(&check.context))
        .collect())
}
