// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What became of what landed: whether a later change of the branch undid
//! it, or changed its lines again soon.

use slath_core::ids::{MergeRequestId, RepoId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::DbError;

/// A landing as commits: what the branch pointed to before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub id: Uuid,
    pub before: String,
    pub after: String,
}

/// Whether something has landed on one of these branches that isn't undone
/// yet.
pub async fn is_watched(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branches: &[String],
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM mr_landings
               WHERE repo_id = $1 AND target_branch = ANY($2)
                   AND outcome IS DISTINCT FROM 'reverted') AS "is_watched!""#,
        repo.as_uuid(),
        branches
    )
    .fetch_one(exec)
    .await?)
}

/// Landings on a branch whose undoing hasn't been worked out, the oldest
/// first.
pub async fn without_digest(
    exec: impl PgExecutor<'_>,
    (repo, branch): (RepoId, &str),
    limit: i64,
) -> Result<Vec<Span>, DbError> {
    Ok(sqlx::query_as!(
        Span,
        "SELECT id, before_oid AS before, after_oid AS after FROM mr_landings
         WHERE repo_id = $1 AND target_branch = $2 AND undo_digest IS NULL AND NOT is_incomplete
         ORDER BY landed_at LIMIT $3",
        repo.as_uuid(),
        branch,
        limit
    )
    .fetch_all(exec)
    .await?)
}

/// Keeps what undoing a landing would change; `None` if that's too large to
/// compare.
pub async fn set_digest(
    exec: impl PgExecutor<'_>,
    id: Uuid,
    digest: Option<&[u8; 32]>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_landings SET undo_digest = $2, is_incomplete = $2::bytea IS NULL WHERE id = $1",
        id,
        digest.map(<[u8; 32]>::as_slice)
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The landings on a branch that a change with this digest may undo, the
/// newest first.
pub async fn maybe_undone(
    exec: impl PgExecutor<'_>,
    (repo, branch): (RepoId, &str),
    digest: &[u8; 32],
    limit: i64,
) -> Result<Vec<Span>, DbError> {
    Ok(sqlx::query_as!(
        Span,
        "SELECT id, before_oid AS before, after_oid AS after FROM mr_landings
         WHERE repo_id = $1 AND target_branch = $2 AND undo_digest = $3
             AND outcome IS DISTINCT FROM 'reverted'
         ORDER BY landed_at DESC LIMIT $4",
        repo.as_uuid(),
        branch,
        digest.as_slice(),
        limit
    )
    .fetch_all(exec)
    .await?)
}

/// Those of the last days that have no outcome yet, the oldest first.
pub async fn recent(
    exec: impl PgExecutor<'_>,
    (repo, branch): (RepoId, &str),
    days: i32,
) -> Result<Vec<Span>, DbError> {
    Ok(sqlx::query_as!(
        Span,
        "SELECT id, before_oid AS before, after_oid AS after FROM mr_landings
         WHERE repo_id = $1 AND target_branch = $2 AND outcome IS NULL
             AND landed_at > now() - make_interval(days => $3)
         ORDER BY landed_at, id",
        repo.as_uuid(),
        branch,
        days
    )
    .fetch_all(exec)
    .await?)
}

/// Notes that a change since these landed was too large to compare.
pub async fn set_incomplete(exec: impl PgExecutor<'_>, ids: &[Uuid]) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_landings SET is_incomplete = true WHERE id = ANY($1)",
        ids
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// What happened to a landing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Reverted,
    ChangedAgain,
}

impl Outcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reverted => "reverted",
            Self::ChangedAgain => "changed_again",
        }
    }
}

/// The merge request that brought a commit to its target branch, and its
/// number.
pub async fn brought_by(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
) -> Result<Option<(MergeRequestId, i32)>, DbError> {
    let mr = sqlx::query!(
        "SELECT id, number FROM merge_requests WHERE repo_id = $1
             AND ((state = 'merged' AND merged_oid = $2)
                 OR id IN (SELECT mr_id FROM mr_landings WHERE repo_id = $1 AND after_oid = $2))
         LIMIT 1",
        repo.as_uuid(),
        commit
    )
    .fetch_optional(exec)
    .await?;
    Ok(mr.map(|mr| (MergeRequestId::from_uuid(mr.id), mr.number)))
}

/// Keeps the first outcome of each; only a revert replaces another one. What
/// the parts of one merge request do to each other is no outcome. Returns
/// those that it's new for: their merge requests, and whether only a part of
/// those landed so.
pub async fn set_outcome(
    exec: impl PgExecutor<'_>,
    ids: &[Uuid],
    outcome: Outcome,
    (commit, mr): (&str, Option<MergeRequestId>),
) -> Result<Vec<(MergeRequestId, bool)>, DbError> {
    let set = sqlx::query!(
        r#"UPDATE mr_landings l SET outcome = $2, outcome_oid = $3, outcome_mr_id = $4,
             outcome_at = now()
         WHERE id = ANY($1) AND ($4::uuid IS NULL OR mr_id <> $4)
             AND (outcome IS NULL OR (outcome <> 'reverted' AND $2 = 'reverted'))
         RETURNING mr_id, EXISTS (SELECT 1 FROM mr_landings o
             WHERE o.mr_id = l.mr_id AND o.id <> l.id) AS "is_part!""#,
        ids,
        outcome.as_str(),
        commit,
        mr.map(|mr| *mr.as_uuid())
    )
    .fetch_all(exec)
    .await?;
    let set = set.into_iter();
    Ok(set
        .map(|l| (MergeRequestId::from_uuid(l.mr_id), l.is_part))
        .collect())
}

/// How the landings on a branch under one tier turned out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub branch: String,
    /// `None` where the branch had no tiers.
    pub tier: Option<String>,
    /// What a check proposed.
    pub proposed: Option<String>,
    pub landings: i64,
    pub reverted: i64,
    pub changed_again: i64,
    /// Something was too large to compare.
    pub unknown: i64,
    /// Still within the days in which a change of its lines counts.
    pub open: i64,
}

/// Counts what has landed in the last `days`, for each branch, tier, and
/// proposed tier. A landing is open for `window` days.
pub async fn count(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: Option<&str>,
    (days, window): (i32, i32),
) -> Result<Vec<Count>, DbError> {
    Ok(sqlx::query_as!(
        Count,
        r#"SELECT target_branch AS branch, tier, proposed_tier AS proposed,
               count(*) AS "landings!",
               count(*) FILTER (WHERE outcome = 'reverted') AS "reverted!",
               count(*) FILTER (WHERE outcome = 'changed_again') AS "changed_again!",
               count(*) FILTER (WHERE outcome IS NULL AND is_incomplete) AS "unknown!",
               count(*) FILTER (WHERE outcome IS NULL AND NOT is_incomplete
                   AND landed_at > now() - make_interval(days => $4)) AS "open!"
           FROM mr_landings
           WHERE repo_id = $1 AND ($2::text IS NULL OR target_branch = $2)
               AND landed_at > now() - make_interval(days => $3)
           GROUP BY target_branch, tier, proposed_tier
           ORDER BY target_branch, tier NULLS LAST, proposed_tier NULLS LAST"#,
        repo.as_uuid(),
        branch,
        days,
        window
    )
    .fetch_all(exec)
    .await?)
}
