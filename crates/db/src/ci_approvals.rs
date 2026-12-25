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

/// Approves the runs of a commit that wait for it. Returns their IDs and
/// numbers.
pub async fn approve(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
    by: UserId,
) -> Result<Vec<(RunId, i32)>, DbError> {
    let approved = sqlx::query!(
        "UPDATE workflow_runs SET state = 'waiting', approved_by = $3, approved_at = now()
         WHERE repo_id = $1 AND commit_oid = $2 AND state = 'awaiting_approval'
         RETURNING id, number",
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
