// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whom an open merge request waits on.

use slath_core::ids::{MergeRequestId, UserId};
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
