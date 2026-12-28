// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Commits of merge requests that a person vouches for, so that CI runs them
//! as if that person had pushed them.

use slath_core::ids::{MergeRequestId, RepoId, RunId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// Writes down that a person vouches for a commit. Who did so last counts.
pub async fn add(
    exec: impl PgExecutor<'_>,
    (mr, revision): (MergeRequestId, i32),
    commit: &str,
    by: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO ci_vouches (mr_id, commit_oid, revision, user_id) VALUES ($1, $2, $3, $4)
         ON CONFLICT (mr_id, commit_oid) DO UPDATE
         SET revision = $3, user_id = $4, created_at = now()",
        mr.as_uuid(),
        commit,
        revision,
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Who vouches for a commit of a merge request.
pub async fn of_commit(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    commit: &str,
) -> Result<Option<UserId>, DbError> {
    let by = sqlx::query_scalar!(
        "SELECT user_id FROM ci_vouches WHERE mr_id = $1 AND commit_oid = $2",
        mr.as_uuid(),
        commit
    );
    Ok(by.fetch_optional(exec).await?.map(UserId::from_uuid))
}

/// The repository of a run of a merge request, and who vouches for its
/// commit.
pub async fn of_run(
    exec: impl PgExecutor<'_>,
    run: RunId,
) -> Result<Option<(RepoId, UserId)>, DbError> {
    let row = sqlx::query!(
        "SELECT r.repo_id, v.user_id FROM workflow_runs r
         JOIN ci_vouches v ON v.mr_id = r.mr_id AND v.commit_oid = r.commit_oid
         WHERE r.id = $1",
        run.as_uuid()
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| {
        (
            RepoId::from_uuid(row.repo_id),
            UserId::from_uuid(row.user_id),
        )
    }))
}

/// The merge request of a run with its revision, and the run's contexts.
pub async fn subject_of(
    exec: impl PgExecutor<'_>,
    run: RunId,
) -> Result<Option<(MergeRequestId, i32, serde_json::Value)>, DbError> {
    let row = sqlx::query!(
        r#"SELECT mr_id AS "mr!", revision AS "revision!", contexts FROM workflow_runs
           WHERE id = $1 AND mr_id IS NOT NULL AND revision IS NOT NULL"#,
        run.as_uuid()
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| {
        (
            MergeRequestId::from_uuid(row.mr),
            row.revision,
            row.contexts,
        )
    }))
}

/// The runs of a merge request for a commit that haven't ended and aren't
/// trusted, with their numbers and how often they have been tried.
pub async fn external_runs(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    commit: &str,
) -> Result<Vec<(RunId, i32, i32)>, DbError> {
    let rows = sqlx::query!(
        "SELECT id, number, attempt FROM workflow_runs
         WHERE mr_id = $1 AND commit_oid = $2 AND trust = 'external' AND finished_at IS NULL
         ORDER BY number",
        mr.as_uuid(),
        commit
    );
    let rows = rows.fetch_all(exec).await?.into_iter();
    Ok(rows
        .map(|row| (RunId::from_uuid(row.id), row.number, row.attempt))
        .collect())
}

/// Lets a run that has no jobs yet go on as a trusted one. It leaves its
/// group, since trusted runs have their own.
pub async fn trust(
    exec: impl PgExecutor<'_>,
    run: RunId,
    by: UserId,
    contexts: &serde_json::Value,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE workflow_runs SET trust = 'trusted', vouched_by = ARRAY[$2::uuid], contexts = $3,
             isolated_for = NULL, withheld_secrets = '{}', concurrency_group = NULL,
             state = 'waiting'
         WHERE id = $1 AND state IN ('awaiting_approval', 'waiting')",
        run.as_uuid(),
        by.as_uuid(),
        contexts
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Stops the jobs of a run that no runner has yet. Their checks go on
/// waiting, since the next attempt has them again.
pub async fn stop_waiting(exec: impl PgExecutor<'_>, run: RunId, why: &str) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_jobs SET state = 'cancelled', message = $2, finished_at = now(), reported = 'error'
         WHERE run_id = $1 AND state IN ('waiting', 'queued')",
        run.as_uuid(),
        why
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Who has reviewed exactly this revision as a whole and didn't ask for
/// changes last, except for the author. With a single change, a review of
/// that is one of the whole.
pub async fn reviewers(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    revision: i32,
) -> Result<Vec<UserId>, DbError> {
    let people = sqlx::query_scalar!(
        r#"SELECT latest.reviewer_id AS "id!" FROM (
             SELECT DISTINCT ON (r.reviewer_id) r.reviewer_id, r.verdict
             FROM mr_reviews r
             JOIN merge_requests m ON m.id = r.mr_id
             JOIN users u ON u.id = r.reviewer_id AND u.kind = 'human' AND u.state = 'active'
             WHERE r.mr_id = $1 AND r.revision_seq = $2 AND (r.change_id IS NULL OR 1 = (
                   SELECT count(*) FROM mr_change_versions v
                   JOIN mr_revisions x ON x.id = v.revision_id
                   WHERE x.mr_id = $1 AND x.seq = $2))
               AND NOT r.deferred AND r.reviewer_id IS DISTINCT FROM m.author_id
             ORDER BY r.reviewer_id, r.created_at DESC
         ) latest WHERE latest.verdict <> 'request_changes'"#,
        mr.as_uuid(),
        revision
    );
    let people = people.fetch_all(exec).await?.into_iter();
    Ok(people.map(UserId::from_uuid).collect())
}
