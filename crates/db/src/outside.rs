// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository does with merge requests from people who have no role
//! in it, and whom of them its members trust.

use slath_core::ids::{MergeRequestId, NamespaceId, RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;
use crate::repos::Repo;

/// Whose merge requests from outside a repository takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Takes {
    /// Everybody's, like those of its members.
    #[default]
    Open,
    /// Everybody's, but a member looks at them first.
    Triage,
    /// Only those of members and trusted contributors.
    Members,
}

impl Takes {
    pub const ALL: [Self; 3] = [Self::Open, Self::Triage, Self::Members];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Triage => "triage",
            Self::Members => "members",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == value)
    }
}

/// Holds the repository until the transaction ends, so that nobody opens a
/// merge request in between.
pub async fn lock(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT id FROM repositories WHERE id = $1 FOR NO KEY UPDATE",
        repo.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(())
}

/// Puts a merge request into triage, unless a member has accepted it before.
pub async fn wait_in_triage(exec: impl PgExecutor<'_>, id: MergeRequestId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_requests m SET attention = 'triage'
         WHERE m.id = $1 AND NOT EXISTS (
             SELECT 1 FROM timeline_events e
             WHERE e.subject_kind = 'merge_request' AND e.subject_id = m.id AND e.kind = 'accepted')",
        id.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A repository's rules for merge requests from outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rules {
    pub takes: Takes,
    /// How many one person can have open at once.
    pub open_max: Option<i16>,
}

impl Rules {
    /// A value that this version doesn't know counts as the strictest.
    #[must_use]
    pub fn of(repo: &Repo) -> Self {
        Self {
            takes: Takes::parse(&repo.outside_merge_requests).unwrap_or(Takes::Members),
            open_max: repo.outside_open_max,
        }
    }
}

pub async fn set_rules(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    rules: Rules,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE repositories SET outside_merge_requests = $2, outside_open_max = $3, updated_at = now()
         WHERE id = $1",
        repo.as_uuid(),
        rules.takes.as_str(),
        rules.open_max
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Where somebody is trusted: in one repository, or in all of a namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Within {
    Repo(RepoId),
    Namespace(NamespaceId),
}

impl Within {
    const fn ids(&self) -> (Option<&Uuid>, Option<&Uuid>) {
        match self {
            Self::Repo(id) => (Some(id.as_uuid()), None),
            Self::Namespace(id) => (None, Some(id.as_uuid())),
        }
    }
}

/// Somebody from outside whom the members trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    pub name: String,
    /// Who said so; `None` once their account is deleted.
    pub by: Option<String>,
    pub since: OffsetDateTime,
}

/// By name.
pub async fn trusted(
    exec: impl PgExecutor<'_>,
    within: Within,
    (offset, limit): (i64, i64),
) -> Result<Vec<Trusted>, DbError> {
    let (repo, namespace) = within.ids();
    let rows = sqlx::query!(
        r#"SELECT n.name::text AS "name!", t.created_at,
                  (SELECT bn.name::text FROM users b JOIN namespaces bn ON bn.id = b.namespace_id
                   WHERE b.id = t.trusted_by AND b.state <> 'deleted') AS by
           FROM trusted_contributors t
           JOIN users u ON u.id = t.user_id AND u.state <> 'deleted'
           JOIN namespaces n ON n.id = u.namespace_id
           WHERE t.repo_id = $1 OR t.namespace_id = $2
           ORDER BY n.name OFFSET $3 LIMIT $4"#,
        repo,
        namespace,
        offset,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Trusted {
            name: r.name,
            by: r.by,
            since: r.created_at,
        })
        .collect())
}

/// Says whether they weren't trusted there before.
pub async fn trust(
    exec: impl PgExecutor<'_>,
    within: Within,
    user: UserId,
    by: UserId,
) -> Result<bool, DbError> {
    let (repo, namespace) = within.ids();
    let done = sqlx::query!(
        "INSERT INTO trusted_contributors (id, repo_id, namespace_id, user_id, trusted_by)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        Uuid::now_v7(),
        repo,
        namespace,
        user.as_uuid(),
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Says whether they were trusted there.
pub async fn untrust(
    exec: impl PgExecutor<'_>,
    within: Within,
    user: UserId,
) -> Result<bool, DbError> {
    let (repo, namespace) = within.ids();
    let done = sqlx::query!(
        "DELETE FROM trusted_contributors WHERE user_id = $3 AND (repo_id = $1 OR namespace_id = $2)",
        repo,
        namespace,
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Whether a person is trusted in a repository, there or in its namespace.
pub async fn is_trusted(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    person: UserId,
) -> Result<bool, DbError> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM trusted_contributors t JOIN repositories r ON r.id = $1
               WHERE t.user_id = $2 AND (t.repo_id = r.id OR t.namespace_id = r.namespace_id)
           ) AS "found!""#,
        repo.as_uuid(),
        person.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok(found)
}

/// How many merge requests of a person and of their bots are open.
pub async fn open_of(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    person: UserId,
) -> Result<i64, DbError> {
    let open = sqlx::query_scalar!(
        r#"SELECT count(*) AS "open!" FROM merge_requests m
           WHERE m.repo_id = $1 AND m.state = 'open'
             AND m.author_id IN (SELECT $2 UNION ALL SELECT id FROM users
                                 WHERE kind = 'bot' AND bot_owner_kind = 'user' AND bot_owner_id = $2)"#,
        repo.as_uuid(),
        person.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok(open)
}

/// How many merge requests wait for a member's look.
pub async fn waiting(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<i64, DbError> {
    let waiting = sqlx::query_scalar!(
        r#"SELECT count(*) AS "waiting!" FROM merge_requests
           WHERE repo_id = $1 AND attention = 'triage' AND state = 'open'"#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok(waiting)
}

/// What helps to decide about a merge request from outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub mr: MergeRequestId,
    /// The author's other merge requests here that are merged, and that
    /// were closed.
    pub landed: i64,
    pub closed: i64,
}

pub async fn facts(
    exec: impl PgExecutor<'_>,
    mrs: &[MergeRequestId],
) -> Result<Vec<Facts>, DbError> {
    let ids: Vec<Uuid> = mrs.iter().map(|id| *id.as_uuid()).collect();
    let rows = sqlx::query!(
        r#"SELECT m.id, o.landed AS "landed!", o.closed AS "closed!"
           FROM merge_requests m
           CROSS JOIN LATERAL (
               SELECT count(*) FILTER (WHERE x.state = 'merged') AS landed,
                      count(*) FILTER (WHERE x.state = 'closed') AS closed
               FROM merge_requests x
               WHERE x.repo_id = m.repo_id AND x.author_id = m.author_id AND x.id <> m.id) o
           WHERE m.id = ANY($1)"#,
        &ids
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Facts {
            mr: MergeRequestId::from_uuid(r.id),
            landed: r.landed,
            closed: r.closed,
        })
        .collect())
}
