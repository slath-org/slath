// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Approval of CI runs with code that nobody has vouched for. It counts for
//! a commit: what's approved is the code, whatever starts it.

use slath_core::ids::{MergeRequestId, RepoId, RunId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// Who has approved the code of a commit: a person, or a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval {
    /// Missing also if the account was deleted.
    pub by: Option<UserId>,
}

/// Approves the runs of a commit that wait for it, and those that may only
/// use runners for one job: from now on, they can use others, too. Returns
/// their IDs and numbers.
pub async fn approve(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
    by: UserId,
) -> Result<Vec<(RunId, i32)>, DbError> {
    let approved = sqlx::query!(
        r#"WITH approved AS (
             UPDATE workflow_runs SET approved_by = $3, approved_at = now(), isolated_for = NULL,
                 state = CASE state WHEN 'awaiting_approval' THEN 'waiting' ELSE state END
             WHERE repo_id = $1 AND commit_oid = $2 AND (state = 'awaiting_approval'
                 OR (isolated_for IS NOT NULL AND state IN ('waiting', 'running')))
             RETURNING id, number
         ), freed AS (
             UPDATE ci_jobs j SET is_isolated = false FROM approved
             WHERE j.run_id = approved.id AND j.is_isolated AND j.state IN ('waiting', 'queued')
         )
         SELECT id AS "id!", number AS "number!" FROM approved"#,
        repo.as_uuid(),
        commit,
        by.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    let approved = approved.into_iter();
    Ok(approved
        .map(|run| (RunId::from_uuid(run.id), run.number))
        .collect())
}

/// The latest approval of a commit, if there is one.
pub async fn of_commit(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
) -> Result<Option<Approval>, DbError> {
    let found = sqlx::query!(
        "SELECT approved_by FROM workflow_runs
         WHERE repo_id = $1 AND commit_oid = $2 AND approved_at IS NOT NULL
         ORDER BY approved_at DESC LIMIT 1",
        repo.as_uuid(),
        commit
    )
    .fetch_optional(exec)
    .await?;
    Ok(found.map(|run| Approval {
        by: run.approved_by.map(UserId::from_uuid),
    }))
}

/// The author of a merge request, if the repository's settings approve what
/// they push: a person whose merge requests have been merged there before.
pub async fn known_author(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<UserId>, DbError> {
    let author = sqlx::query_scalar!(
        "SELECT u.id FROM merge_requests m
         JOIN repositories r ON r.id = m.repo_id
         JOIN users u ON u.id = m.author_id AND u.kind = 'human' AND u.state = 'active'
         WHERE m.id = $1 AND r.auto_approve_external_for = 'previous_contributors'
             AND EXISTS (SELECT 1 FROM merge_requests o
                 WHERE o.repo_id = m.repo_id AND o.author_id = u.id AND o.state = 'merged'
                     AND o.id <> m.id)",
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(author.map(UserId::from_uuid))
}

/// The runs of older revisions that still wait for approval.
pub async fn outdated(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    revision: i32,
) -> Result<Vec<RunId>, DbError> {
    let runs = sqlx::query_scalar!(
        "SELECT id FROM workflow_runs
         WHERE mr_id = $1 AND revision < $2 AND state = 'awaiting_approval'
         ORDER BY id FOR UPDATE",
        mr.as_uuid(),
        revision
    )
    .fetch_all(exec)
    .await?;
    Ok(runs.into_iter().map(RunId::from_uuid).collect())
}
