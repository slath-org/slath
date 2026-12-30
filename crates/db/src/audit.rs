// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The append-only audit log.

use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

/// One event to record.
#[derive(Debug, Clone)]
pub struct NewEvent<'a> {
    pub actor_id: Option<uuid::Uuid>,
    pub actor_ip: Option<&'a str>,
    pub action: &'a str,
    pub target_kind: &'a str,
    pub target_id: Option<uuid::Uuid>,
    pub repo_id: Option<uuid::Uuid>,
    pub org_id: Option<uuid::Uuid>,
    pub data: serde_json::Value,
}

/// Records an event. One about a repository of an organization also counts
/// as the organization's, so its owners see it without every caller having
/// to think of it.
pub async fn insert(exec: impl PgExecutor<'_>, e: &NewEvent<'_>) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO audit_events (id, actor_id, actor_ip, action, target_kind, target_id, repo_id, org_id, data)
         VALUES ($1, $2, $3::text::inet, $4, $5, $6, $7,
                 COALESCE($8::uuid, (SELECT o.id FROM repositories r
                                       JOIN organizations o ON o.namespace_id = r.namespace_id
                                      WHERE r.id = $7)), $9)",
        uuid::Uuid::now_v7(),
        e.actor_id,
        e.actor_ip,
        e.action,
        e.target_kind,
        e.target_id,
        e.repo_id,
        e.org_id,
        e.data,
    )
    .execute(exec)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Event {
    pub id: uuid::Uuid,
    pub actor: Option<String>,
    pub actor_ip: Option<String>,
    pub action: String,
    pub target_kind: String,
    pub target_id: Option<uuid::Uuid>,
    /// What the target is called now: `ns/name` of a repository,
    /// `ns/name!7` of a merge request, or the name of an account or
    /// organization. None for other kinds and for what's gone.
    pub target_name: Option<String>,
    pub data: serde_json::Value,
    pub created_at: OffsetDateTime,
}

/// Filters for listing events.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Prefix of the action (e.g. `repo.`).
    pub action: Option<String>,
    /// Actor username (exact, case-insensitive).
    pub actor: Option<String>,
    /// Only events of this organization.
    pub org_id: Option<uuid::Uuid>,
}

/// Newest events first.
pub async fn list(
    exec: impl PgExecutor<'_>,
    f: &Filter,
    offset: i64,
    limit: i64,
) -> Result<Vec<Event>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT e.id, n.name::text AS actor, host(e.actor_ip) AS actor_ip, e.action, e.target_kind, e.target_id, e.data, e.created_at,
                  CASE e.target_kind
                    WHEN 'repository' THEN
                      (SELECT tn.name::text || '/' || t.name::text FROM repositories t
                         JOIN namespaces tn ON tn.id = t.namespace_id
                        WHERE t.id = e.target_id AND t.state <> 'deleting')
                    WHEN 'merge_request' THEN
                      (SELECT tn.name::text || '/' || t.name::text || '!' || m.number FROM merge_requests m
                         JOIN repositories t ON t.id = m.repo_id
                         JOIN namespaces tn ON tn.id = t.namespace_id
                        WHERE m.id = e.target_id AND t.state <> 'deleting')
                    WHEN 'user' THEN
                      (SELECT tn.name::text FROM users t JOIN namespaces tn ON tn.id = t.namespace_id
                        WHERE t.id = e.target_id AND t.state <> 'deleted')
                    WHEN 'organization' THEN
                      (SELECT tn.name::text FROM organizations t JOIN namespaces tn ON tn.id = t.namespace_id
                        WHERE t.id = e.target_id)
                  END AS "target_name?"
           FROM audit_events e
           LEFT JOIN users u ON u.id = e.actor_id
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE ($1::text IS NULL OR e.action LIKE replace(replace($1, '%', '\%'), '_', '\_') || '%')
             AND ($2::text IS NULL OR n.name = $2::citext)
             AND ($3::uuid IS NULL OR e.org_id = $3)
           ORDER BY e.created_at DESC, e.id DESC OFFSET $4 LIMIT $5"#,
        f.action,
        f.actor,
        f.org_id,
        offset,
        limit,
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Event {
            id: r.id,
            actor: r.actor,
            actor_ip: r.actor_ip,
            action: r.action,
            target_kind: r.target_kind,
            target_id: r.target_id,
            target_name: r.target_name,
            data: r.data,
            created_at: r.created_at,
        })
        .collect())
}

/// Deletes events older than `days` (the retention period).
pub async fn purge(tx: &mut sqlx::PgConnection, days: i32) -> Result<u64, DbError> {
    sqlx::query!("SET LOCAL slath.audit_purge = 'on'")
        .execute(&mut *tx)
        .await?;
    let r = sqlx::query!(
        "DELETE FROM audit_events WHERE created_at < now() - make_interval(days => $1)",
        days
    )
    .execute(&mut *tx)
    .await?;
    Ok(r.rows_affected())
}
