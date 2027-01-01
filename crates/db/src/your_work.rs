// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A person's work across repositories, for Your work's lists: open merge
//! requests they wrote or are asked to review, and open issues assigned to
//! them, in repositories they read. The read check here (visibility, or
//! the person's role) lets pages and counts agree; the service checks each
//! row again.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;

use crate::DbError;
use crate::issues::Issue;
use crate::merge_requests::MergeRequest;

/// Whose merge requests: written by the person, or asking for their review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Author,
    Reviewer,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Author => "author",
            Role::Reviewer => "reviewer",
        }
    }
}

/// How many of the person's merge requests each readiness tone has, from
/// current snapshots (`unknown`: none current).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToneCounts {
    pub ready: i64,
    pub blocking: i64,
    pub waiting: i64,
    pub unknown: i64,
}

impl ToneCounts {
    #[must_use]
    pub fn total(&self) -> i64 {
        self.ready + self.blocking + self.waiting + self.unknown
    }
}

/// A page of the person's open merge requests in a role, ready first,
/// then blocking, then waiting, then not computed, each most recently
/// updated first.
pub async fn mrs(
    exec: impl PgExecutor<'_>,
    user: UserId,
    role: Role,
    offset: i64,
    limit: i64,
) -> Result<Vec<MergeRequest>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.repo_id, m.number, m.author_id, n.name::text AS author, m.title, m.description,
                  m.draft, m.attention, m.origin, m.target_branch, m.source_repo_id, m.source_ref, m.allow_maintainer_edits,
                  m.state, m.milestone_id, m.delete_source_on_merge, m.merged_at, m.merged_oid, m.closed_at, m.source_findings,
                  m.accountable_id, m.accountable_how, m.accountable_offer_id, m.close_reason,
                  m.created_at, m.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'merge_request' AND c.subject_id = m.id
                     AND c.deleted_at IS NULL) AS "comments!",
                  (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS head_oid,
                  (SELECT count(*)::int FROM mr_revisions v WHERE v.mr_id = m.id) AS "revisions!"
           FROM merge_requests m
           JOIN repositories p ON p.id = m.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting'
           LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
             AND r.built_generation = r.generation AND r.built_format = $5
           WHERE m.state = 'open'
             AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))
             AND CASE WHEN $4 = 'author' THEN m.author_id = $1
                 ELSE NOT m.draft AND m.attention = 'ready' AND m.author_id IS DISTINCT FROM $1
                      AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                          AND (rv.user_id = $1 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $1)))
                 END
           ORDER BY CASE r.tone WHEN 'done' THEN 1 WHEN 'blocking' THEN 2 WHEN 'waiting' THEN 3 ELSE 4 END,
                    m.updated_at DESC, m.id
           OFFSET $2 LIMIT $3"#,
        user.as_uuid(),
        offset,
        limit,
        role.as_str(),
        crate::mr_readiness::FORMAT,
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| crate::merge_requests::to_mr!(r))
        .collect())
}

/// The person's open merge requests in a role by readiness tone.
pub async fn mr_counts(
    exec: impl PgExecutor<'_>,
    user: UserId,
    role: Role,
) -> Result<ToneCounts, DbError> {
    let r = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE r.tone = 'done') AS "ready!",
                  count(*) FILTER (WHERE r.tone = 'blocking') AS "blocking!",
                  count(*) FILTER (WHERE r.tone = 'waiting') AS "waiting!",
                  count(*) FILTER (WHERE r.tone IS NULL) AS "unknown!"
           FROM merge_requests m
           JOIN repositories p ON p.id = m.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting'
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
             AND r.built_generation = r.generation AND r.built_format = $3
           WHERE m.state = 'open'
             AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))
             AND CASE WHEN $2 = 'author' THEN m.author_id = $1
                 ELSE NOT m.draft AND m.attention = 'ready' AND m.author_id IS DISTINCT FROM $1
                      AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                          AND (rv.user_id = $1 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $1)))
                 END"#,
        user.as_uuid(),
        role.as_str(),
        crate::mr_readiness::FORMAT,
    )
    .fetch_one(exec)
    .await?;
    Ok(ToneCounts {
        ready: r.ready,
        blocking: r.blocking,
        waiting: r.waiting,
        unknown: r.unknown,
    })
}

/// The person's open merge requests in a role whose readiness snapshot
/// isn't current, most recently updated first, at most `limit`.
pub async fn outdated_mrs(
    exec: impl PgExecutor<'_>,
    user: UserId,
    role: Role,
    limit: i64,
) -> Result<Vec<(MergeRequestId, RepoId)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.repo_id
           FROM merge_requests m
           JOIN repositories p ON p.id = m.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting'
           WHERE m.state = 'open'
             AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))
             AND CASE WHEN $2 = 'author' THEN m.author_id = $1
                 ELSE NOT m.draft AND m.attention = 'ready' AND m.author_id IS DISTINCT FROM $1
                      AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                          AND (rv.user_id = $1 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $1)))
                 END
             AND NOT EXISTS (SELECT 1 FROM mr_readiness r WHERE r.mr_id = m.id
                 AND r.built_generation = r.generation AND r.built_format = $3)
           ORDER BY m.updated_at DESC, m.id
           LIMIT $4"#,
        user.as_uuid(),
        role.as_str(),
        crate::mr_readiness::FORMAT,
        limit,
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                MergeRequestId::from_uuid(r.id),
                RepoId::from_uuid(r.repo_id),
            )
        })
        .collect())
}

/// A page of the open issues assigned to the person, in repositories with
/// issues that they read, most recently updated first.
pub async fn assigned(
    exec: impl PgExecutor<'_>,
    user: UserId,
    offset: i64,
    limit: i64,
) -> Result<Vec<Issue>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT i.id, i.repo_id, i.number, i.author_id, n.name::text AS author, i.title, i.body, i.origin, i.state,
                  i.state_reason, i.milestone_id, i.project, i.closed_at, i.created_at, i.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'issue' AND c.subject_id = i.id
                     AND c.deleted_at IS NULL) AS "comments!"
           FROM issue_assignees a
           JOIN issues i ON i.id = a.issue_id
           JOIN repositories p ON p.id = i.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting' AND p.issues_enabled
           LEFT JOIN users u ON u.id = i.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE a.user_id = $1 AND i.state = 'open'
             AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))
           ORDER BY i.updated_at DESC, i.id
           OFFSET $2 LIMIT $3"#,
        user.as_uuid(),
        offset,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| crate::issues::to_issue!(r))
        .collect())
}

/// How many open issues are assigned to the person (see [`assigned`]).
pub async fn assigned_count(exec: impl PgExecutor<'_>, user: UserId) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!"
           FROM issue_assignees a
           JOIN issues i ON i.id = a.issue_id
           JOIN repositories p ON p.id = i.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting' AND p.issues_enabled
           WHERE a.user_id = $1 AND i.state = 'open'
             AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))"#,
        user.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}
