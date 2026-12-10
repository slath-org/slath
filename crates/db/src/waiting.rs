// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whom an open merge request waits on, and the review reminders sent
//! about it: each waiting-on entry at most once per age.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// A review request still pending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub user: Option<UserId>,
    pub team: Option<uuid::Uuid>,
    /// The user's name, or `org/team`.
    pub name: String,
    /// When it was made, or last made again.
    pub since: OffsetDateTime,
}

/// The pending review requests of a merge request, oldest first.
pub async fn pending(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<Pending>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.user_id, r.team_id,
                  COALESCE(un.name::text, tn.name::text || '/' || t.name::text) AS "name!",
                  COALESCE(r.requested_at, r.created_at) AS "since!"
           FROM mr_reviewers r
           LEFT JOIN users u ON u.id = r.user_id
           LEFT JOIN namespaces un ON un.id = u.namespace_id
           LEFT JOIN teams t ON t.id = r.team_id
           LEFT JOIN organizations o ON o.id = t.org_id
           LEFT JOIN namespaces tn ON tn.id = o.namespace_id
           WHERE r.mr_id = $1 AND r.state = 'requested'
             AND (un.name IS NOT NULL OR tn.name IS NOT NULL)
           ORDER BY 4, 3"#,
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Pending {
            user: r.user_id.map(UserId::from_uuid),
            team: r.team_id,
            name: r.name,
            since: r.since,
        })
        .collect())
}

/// When the newest request for changes on a merge request was made.
pub async fn newest_change_request(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<OffsetDateTime>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT max(created_at) FROM mr_reviews WHERE mr_id = $1 AND verdict = 'request_changes'",
        mr.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// A repository's reminder ages in days, ascending; empty when off.
pub async fn days(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<Vec<i16>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT review_reminder_days FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .unwrap_or_default())
}

/// Sets a repository's reminder ages (checked by the caller).
pub async fn set_days(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    days: &[i16],
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE repositories SET review_reminder_days = $2, updated_at = now() WHERE id = $1",
        repo.as_uuid(),
        days
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Open merge requests that aren't drafts, in repositories with
/// reminders, where something has waited at least the repository's
/// first age: a pending review request or a request for changes. At
/// most `limit`, those waiting longest first.
pub async fn candidates(
    exec: impl PgExecutor<'_>,
    limit: i64,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        r#"SELECT m.id AS "id!" FROM merge_requests m
           JOIN repositories p ON p.id = m.repo_id
           CROSS JOIN LATERAL (
               SELECT min(COALESCE(r.requested_at, r.created_at)) AS at
               FROM mr_reviewers r WHERE r.mr_id = m.id AND r.state = 'requested'
               UNION ALL
               SELECT max(v.created_at) FROM mr_reviews v
               WHERE v.mr_id = m.id AND v.verdict = 'request_changes'
           ) w
           WHERE m.state = 'open' AND NOT m.draft AND p.deleted_at IS NULL
             AND cardinality(p.review_reminder_days) > 0
             AND w.at <= now() - make_interval(days => p.review_reminder_days[1])
           GROUP BY m.id
           ORDER BY min(w.at)
           LIMIT $1"#,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// Records a reminder for `entry` of `mr`, waiting since `since`, at
/// `age` days: `false` when it was already sent.
pub async fn record(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    entry: &str,
    since: OffsetDateTime,
    age: i16,
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "INSERT INTO mr_review_reminders (mr_id, entry, since, age_days) VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
        mr.as_uuid(),
        entry,
        since,
        age
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// The members of a team, for a team's reminder.
pub async fn team_members(
    exec: impl PgExecutor<'_>,
    team: uuid::Uuid,
) -> Result<Vec<UserId>, DbError> {
    let rows = sqlx::query_scalar!("SELECT user_id FROM team_members WHERE team_id = $1", team)
        .fetch_all(exec)
        .await?;
    Ok(rows.into_iter().map(UserId::from_uuid).collect())
}
