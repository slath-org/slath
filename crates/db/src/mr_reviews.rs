// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reviews of merge requests and review requests.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;

use crate::DbError;

/// A submitted review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: uuid::Uuid,
    pub revision_seq: i32,
    pub reviewer_id: Option<UserId>,
    /// `None` once the account is deleted.
    pub reviewer: Option<String>,
    /// `approve`, `request_changes`, or `comment`.
    pub verdict: String,
    pub body: String,
    /// Who wrote the body (origin labels).
    pub origin: Origin,
    pub created_at: time::OffsetDateTime,
    /// The change it reviews (its version in `revision_seq`); `None` for a
    /// review of the whole revision.
    pub change_id: Option<uuid::Uuid>,
    /// That change's display ID.
    pub change: Option<String>,
    /// An approval that leaves the decision to someone else: it never
    /// counts.
    pub deferred: bool,
    /// Whom it leaves the decision to: a user's name or `org/team`;
    /// `None` once they're deleted.
    pub defer_to: Option<String>,
}

/// Whom a deferring approval leaves the decision to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferTo {
    User(UserId),
    Team(uuid::Uuid),
}

pub async fn insert(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    // The revision, and the change of it reviewed (`None`: all of it).
    (revision_seq, change): (i32, Option<uuid::Uuid>),
    reviewer: UserId,
    // The verdict, and for a deferring approval whom it defers to.
    (verdict, defer): (&str, Option<DeferTo>),
    body: &str,
    origin: Origin,
) -> Result<uuid::Uuid, DbError> {
    let id = uuid::Uuid::now_v7();
    let (user, team) = match defer {
        Some(DeferTo::User(u)) => (Some(*u.as_uuid()), None),
        Some(DeferTo::Team(t)) => (None, Some(t)),
        None => (None, None),
    };
    sqlx::query!(
        "INSERT INTO mr_reviews (id, mr_id, revision_seq, reviewer_id, verdict, body, origin, change_id,
                                 deferred, defer_user_id, defer_team_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        id,
        mr.as_uuid(),
        revision_seq,
        reviewer.as_uuid(),
        verdict,
        body,
        origin.as_str(),
        change,
        defer.is_some(),
        user,
        team
    )
    .execute(exec)
    .await?;
    Ok(id)
}

/// Records an approval's coverage: the files in the approved revision's
/// diff, and the ones the approver had viewed.
pub async fn set_coverage(
    conn: &mut sqlx::PgConnection,
    review: uuid::Uuid,
    (files_total, viewed): (i32, &[String]),
    hunks: Option<(i32, i32)>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_reviews SET files_total = $2, hunks_total = $3, hunks_viewed = $4 WHERE id = $1",
        review,
        files_total,
        hunks.map(|h| h.0),
        hunks.map(|h| h.1)
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_review_viewed_files (review_id, path)
         SELECT $1, p FROM unnest($2::text[]) AS p",
        review,
        viewed
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// An approval's coverage: the files in its revision's diff, and the
/// paths the approver had viewed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    pub files_total: i32,
    pub viewed: Vec<String>,
    /// (total, viewed) hunks; `None` when unknown.
    pub hunks: Option<(i32, i32)>,
}

/// The coverage of each of `reviews` that has one.
pub async fn coverage(
    exec: impl PgExecutor<'_>,
    reviews: &[uuid::Uuid],
) -> Result<std::collections::HashMap<uuid::Uuid, Coverage>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.id, r.files_total AS "files_total!", r.hunks_total, r.hunks_viewed,
                  COALESCE(array_agg(v.path ORDER BY v.path) FILTER (WHERE v.path IS NOT NULL),
                           '{}') AS "viewed!"
           FROM mr_reviews r
           LEFT JOIN mr_review_viewed_files v ON v.review_id = r.id
           WHERE r.id = ANY($1) AND r.files_total IS NOT NULL
           GROUP BY r.id, r.files_total, r.hunks_total, r.hunks_viewed"#,
        reviews
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.id,
                Coverage {
                    files_total: r.files_total,
                    viewed: r.viewed,
                    hunks: r.hunks_total.zip(r.hunks_viewed),
                },
            )
        })
        .collect())
}

/// Every review, oldest first.
pub async fn list(exec: impl PgExecutor<'_>, mr: MergeRequestId) -> Result<Vec<Review>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.id, r.revision_seq, r.reviewer_id, n.name::text AS reviewer, r.verdict, r.body,
                  r.origin, r.created_at, r.change_id, c.display_id AS "change?", r.deferred,
                  COALESCE(dn.name::text, tn.name::text || '/' || t.name::text) AS defer_to
           FROM mr_reviews r
           LEFT JOIN users u ON u.id = r.reviewer_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN mr_changes c ON c.id = r.change_id
           LEFT JOIN users du ON du.id = r.defer_user_id AND du.state <> 'deleted'
           LEFT JOIN namespaces dn ON dn.id = du.namespace_id
           LEFT JOIN teams t ON t.id = r.defer_team_id
           LEFT JOIN organizations o ON o.id = t.org_id
           LEFT JOIN namespaces tn ON tn.id = o.namespace_id
           WHERE r.mr_id = $1 ORDER BY r.created_at, r.id"#,
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Review {
            id: r.id,
            revision_seq: r.revision_seq,
            reviewer_id: r.reviewer_id.map(UserId::from_uuid),
            reviewer: r.reviewer,
            verdict: r.verdict,
            body: r.body,
            origin: crate::origin(&r.origin),
            created_at: r.created_at,
            change_id: r.change_id,
            change: r.change,
            deferred: r.deferred,
            defer_to: r.defer_to,
        })
        .collect())
}

/// A requested reviewer: a user or a team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requested {
    pub user: Option<UserId>,
    pub team: Option<uuid::Uuid>,
    /// The user's name, or `org/team`.
    pub name: String,
    /// `requested` or `reviewed`.
    pub state: String,
}

/// The current review requests (not removed).
pub async fn requested(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<Requested>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.user_id, r.team_id, r.state,
                  COALESCE(un.name::text, tn.name::text || '/' || t.name::text) AS "name!"
           FROM mr_reviewers r
           LEFT JOIN users u ON u.id = r.user_id
           LEFT JOIN namespaces un ON un.id = u.namespace_id
           LEFT JOIN teams t ON t.id = r.team_id
           LEFT JOIN organizations o ON o.id = t.org_id
           LEFT JOIN namespaces tn ON tn.id = o.namespace_id
           WHERE r.mr_id = $1 AND r.state <> 'removed'
             AND (un.name IS NOT NULL OR tn.name IS NOT NULL)
           ORDER BY 4"#,
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Requested {
            user: r.user_id.map(UserId::from_uuid),
            team: r.team_id,
            name: r.name,
            state: r.state,
        })
        .collect())
}

pub async fn request_team(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    team: uuid::Uuid,
    by: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_reviewers (id, mr_id, team_id, requested_by) VALUES ($1, $2, $3, $4)
         ON CONFLICT (mr_id, team_id) WHERE team_id IS NOT NULL DO UPDATE SET state = 'requested',
             requested_at = CASE WHEN mr_reviewers.state = 'requested' THEN mr_reviewers.requested_at ELSE now() END",
        uuid::Uuid::now_v7(),
        mr.as_uuid(),
        team,
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Withdraws the request of a user or a team.
pub async fn remove_request(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    user: Option<UserId>,
    team: Option<uuid::Uuid>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_reviewers SET state = 'removed'
         WHERE mr_id = $1 AND (user_id = $2 OR team_id = $3)",
        mr.as_uuid(),
        user.map(|u| *u.as_uuid()),
        team
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A user reviewed: their request, and their teams' requests, are done.
pub async fn mark_reviewed(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    user: UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_reviewers SET state = 'reviewed'
         WHERE mr_id = $1 AND state = 'requested'
           AND (user_id = $2 OR team_id IN (SELECT team_id FROM team_members WHERE user_id = $2))",
        mr.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// An open merge request waiting for the user's review.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub mr: MergeRequestId,
    pub repo: RepoId,
    pub number: i32,
    pub title: String,
    pub namespace: String,
    pub repo_name: String,
    pub author: Option<String>,
    pub updated_at: time::OffsetDateTime,
}

/// How many merge requests [`waiting_for`] lists, in repositories the
/// person reads, for the top bar's count: at most `cap`.
pub async fn waiting_count(
    exec: impl PgExecutor<'_>,
    user: UserId,
    cap: i64,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM (
             SELECT DISTINCT m.id
             FROM mr_reviewers r
             JOIN merge_requests m ON m.id = r.mr_id
             JOIN repositories p ON p.id = m.repo_id AND p.deleted_at IS NULL AND p.state <> 'deleting'
             WHERE r.state = 'requested' AND m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
               AND m.author_id IS DISTINCT FROM $1
               AND (r.user_id = $1 OR r.team_id IN (SELECT team_id FROM team_members WHERE user_id = $1))
               AND (p.visibility IN ('public', 'internal') OR slath_can_read(p.id, $1))
             LIMIT $2) c"#,
        user.as_uuid(),
        cap
    )
    .fetch_one(exec)
    .await?)
}

/// Open, ready merge requests that request a review from `user`, directly
/// or through a team, and that the user didn't author.
pub async fn waiting_for(
    exec: impl PgExecutor<'_>,
    user: UserId,
    limit: i64,
) -> Result<Vec<Waiting>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT DISTINCT m.id, m.repo_id, m.number, m.title, n.name::text AS "namespace!",
                  p.name::text AS "repo_name!", an.name::text AS author, m.updated_at
           FROM mr_reviewers r
           JOIN merge_requests m ON m.id = r.mr_id
           JOIN repositories p ON p.id = m.repo_id AND p.deleted_at IS NULL
           JOIN namespaces n ON n.id = p.namespace_id
           LEFT JOIN users a ON a.id = m.author_id
           LEFT JOIN namespaces an ON an.id = a.namespace_id
           WHERE r.state = 'requested' AND m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
             AND m.author_id IS DISTINCT FROM $1
             AND (r.user_id = $1 OR r.team_id IN (SELECT team_id FROM team_members WHERE user_id = $1))
           ORDER BY m.updated_at DESC
           LIMIT $2"#,
        user.as_uuid(),
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Waiting {
            mr: MergeRequestId::from_uuid(r.id),
            repo: RepoId::from_uuid(r.repo_id),
            number: r.number,
            title: r.title,
            namespace: r.namespace,
            repo_name: r.repo_name,
            author: r.author,
            updated_at: r.updated_at,
        })
        .collect())
}

/// Whether revision `seq` kept the changes and patches of the previous
/// per-change revision.
pub async fn set_same_patches(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    seq: i32,
    same: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_revisions SET same_patches = $3 WHERE mr_id = $1 AND seq = $2",
        mr.as_uuid(),
        seq,
        same
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// `same_patches` of every revision, by revision number.
pub async fn same_patches(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<(i32, Option<bool>)>, DbError> {
    let rows = sqlx::query!(
        "SELECT seq, same_patches FROM mr_revisions WHERE mr_id = $1 ORDER BY seq",
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.seq, r.same_patches)).collect())
}
