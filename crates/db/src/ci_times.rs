// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long the jobs of a workflow took in earlier runs.

use sqlx::PgExecutor;

use crate::DbError;
use crate::ci_runs::RunInfo;

/// A job of an earlier run that went well.
#[derive(Debug, Clone)]
pub struct Earlier {
    pub key: String,
    /// As in [`crate::ci_runs::TaskInfo`].
    pub matrix: Option<String>,
    /// It's all jobs of the matrix together, from the first start to the
    /// last end.
    pub is_whole: bool,
    /// In seconds.
    pub took: i64,
    /// Until a runner took the first one.
    pub waited: i64,
}

/// The last 10 of each job before `run`, those on the same branch first. It
/// looks at 100 runs, so that a workflow with many of them costs no more.
/// Those without the change of a merge request don't count, since they run
/// only its tests.
pub async fn earlier(exec: impl PgExecutor<'_>, run: &RunInfo) -> Result<Vec<Earlier>, DbError> {
    Ok(sqlx::query_as!(
        Earlier,
        r#"WITH recent AS (
             SELECT id, number, ref = $3 AS is_same FROM workflow_runs
             WHERE repo_id = $1 AND workflow_path = $2 AND number < $4 AND finished_at IS NOT NULL
                 AND without_change_of IS NULL
             ORDER BY number DESC LIMIT 100),
         spans AS (
             SELECT j.key, j.matrix, GROUPING(j.matrix) = 1 AS is_whole, r.number, r.is_same,
                 max(j.finished_at) - min(j.started_at) AS took,
                 min(j.started_at) - min(j.queued_at) AS waited
             FROM recent r JOIN ci_jobs j ON j.run_id = r.id
             GROUP BY GROUPING SETS (
                 (j.key, j.matrix, r.number, r.is_same, j.run_attempt),
                 (j.key, r.number, r.is_same, j.run_attempt))
             HAVING bool_and(j.state = 'success')),
         ranked AS (
             SELECT *, row_number() OVER (
                 PARTITION BY key, matrix, is_whole ORDER BY is_same DESC, number DESC) AS place
             FROM spans)
         SELECT key, matrix::text AS matrix, is_whole AS "is_whole!",
             EXTRACT(EPOCH FROM took)::bigint AS "took!",
             EXTRACT(EPOCH FROM waited)::bigint AS "waited!"
         FROM ranked WHERE place <= 10 AND took IS NOT NULL"#,
        run.repo_id.as_uuid(),
        run.workflow_path,
        run.ref_name,
        run.number
    )
    .fetch_all(exec)
    .await?)
}
