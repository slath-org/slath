// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What people have reported to the administrators of the instance.

use slath_core::ids::{RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// What can be reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Issue,
    MergeRequest,
    Comment,
    ReviewComment,
    Account,
    Repository,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Issue,
        Self::MergeRequest,
        Self::Comment,
        Self::ReviewComment,
        Self::Account,
        Self::Repository,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::MergeRequest => "merge_request",
            Self::Comment => "comment",
            Self::ReviewComment => "review_comment",
            Self::Account => "account",
            Self::Repository => "repository",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == s)
    }
}

/// Why something was reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Spam,
    Abuse,
    Illegal,
    Other,
}

impl Reason {
    pub const ALL: [Self; 4] = [Self::Spam, Self::Abuse, Self::Illegal, Self::Other];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spam => "spam",
            Self::Abuse => "abuse",
            Self::Illegal => "illegal",
            Self::Other => "other",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.as_str() == s)
    }
}

/// Something that can be reported, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    pub kind: Kind,
    pub id: Uuid,
    /// Where it is; an account isn't in a repository.
    pub repo: Option<RepoId>,
    pub author: Option<UserId>,
    pub author_name: Option<String>,
    pub title: String,
    pub body: String,
    pub path: String,
    /// A moderator has hidden it.
    pub is_hidden: bool,
}

/// Something of the kind with this ID, unless it's deleted or a draft that
/// only its author sees.
pub async fn thing(
    exec: impl PgExecutor<'_>,
    kind: Kind,
    id: Uuid,
) -> Result<Option<Thing>, DbError> {
    let row = sqlx::query!(
        r#"WITH items AS (
               SELECT 'issue' AS kind, i.id, i.repo_id, i.author_id, i.title, i.body,
                      '/issues/' || i.number AS path
               FROM issues i WHERE i.id = $2 OR i.id = (SELECT subject_id FROM comments WHERE id = $2)
               UNION ALL
               SELECT 'merge_request', m.id, m.repo_id, m.author_id, m.title, m.description,
                      '/merge-requests/' || m.number
               FROM merge_requests m
               WHERE m.id = $2 OR m.id = (SELECT subject_id FROM comments WHERE id = $2)
                  OR m.id = (SELECT t.mr_id FROM mr_thread_comments c
                             JOIN mr_threads t ON t.id = c.thread_id WHERE c.id = $2)
           ), things AS (
               SELECT kind, id, repo_id, author_id, title, body, path, false AS is_hidden FROM items
               UNION ALL
               SELECT 'comment', c.id, c.repo_id, c.author_id, i.title, c.body,
                      i.path || '#comment-' || c.id, c.hidden_at IS NOT NULL
               FROM comments c JOIN items i ON i.id = c.subject_id AND i.kind = c.subject_kind
               WHERE c.id = $2 AND c.deleted_at IS NULL
               UNION ALL
               SELECT 'review_comment', c.id, i.repo_id, c.author_id, i.title, c.body,
                      i.path || '#thread-' || c.thread_id, false
               FROM mr_thread_comments c JOIN mr_threads t ON t.id = c.thread_id
               JOIN items i ON i.id = t.mr_id AND i.kind = 'merge_request'
               WHERE c.id = $2 AND c.deleted_at IS NULL AND NOT c.pending
               UNION ALL
               SELECT 'repository', r.id, r.id,
                      (SELECT o.id FROM users o WHERE o.namespace_id = r.namespace_id),
                      r.name::text, coalesce(r.description, ''), '', false
               FROM repositories r WHERE r.id = $2
               UNION ALL
               SELECT 'account', u.id, NULL, u.id, un.name::text, coalesce(u.display_name, ''),
                      '/' || un.name, false
               FROM users u JOIN namespaces un ON un.id = u.namespace_id
               WHERE u.id = $2 AND u.state <> 'deleted'
           )
           SELECT t.repo_id, t.author_id, an.name::text AS author, t.is_hidden AS "is_hidden!",
                  t.title AS "title!", t.body AS "body!",
                  coalesce('/' || rn.name || '/' || r.name, '') || t.path AS "path!"
           FROM things t
           LEFT JOIN repositories r ON r.id = t.repo_id
           LEFT JOIN namespaces rn ON rn.id = r.namespace_id
           LEFT JOIN users a ON a.id = t.author_id AND a.state <> 'deleted'
           LEFT JOIN namespaces an ON an.id = a.namespace_id
           WHERE t.kind = $1 AND t.id = $2"#,
        kind.as_str(),
        id
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| Thing {
        kind,
        id,
        repo: r.repo_id.map(RepoId::from_uuid),
        author: r.author_id.map(UserId::from_uuid),
        author_name: r.author,
        title: r.title,
        body: r.body,
        path: r.path,
        is_hidden: r.is_hidden,
    }))
}

/// What an account has said about something, while nobody has resolved it.
pub async fn open_by(
    exec: impl PgExecutor<'_>,
    reporter: UserId,
    (kind, target): (Kind, Uuid),
) -> Result<Option<(Reason, String)>, DbError> {
    let row = sqlx::query!(
        "SELECT reason, note FROM content_reports
         WHERE reporter_id = $1 AND kind = $2 AND target_id = $3 AND resolved_at IS NULL",
        reporter.as_uuid(),
        kind.as_str(),
        target
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| (Reason::parse(&r.reason).unwrap_or(Reason::Other), r.note)))
}

/// Reports something as it is, or changes what the reporter has said about
/// it; the copy stays as it was the first time.
pub async fn put(
    exec: impl PgExecutor<'_>,
    reporter: UserId,
    thing: &Thing,
    (reason, note): (Reason, &str),
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO content_reports
             (id, reporter_id, kind, target_id, author_id, title, body, path, reason, note)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (reporter_id, kind, target_id) WHERE resolved_at IS NULL
         DO UPDATE SET reason = excluded.reason, note = excluded.note",
        Uuid::now_v7(),
        reporter.as_uuid(),
        thing.kind.as_str(),
        thing.id,
        thing.author.as_ref().map(UserId::as_uuid),
        thing.title,
        thing.body,
        thing.path,
        reason.as_str(),
        note
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// When the account made the `n`th newest of its reports.
pub async fn nth_newest_of(
    exec: impl PgExecutor<'_>,
    reporter: UserId,
    n: i64,
) -> Result<Option<OffsetDateTime>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT created_at FROM content_reports WHERE reporter_id = $1
         ORDER BY created_at DESC OFFSET $2 LIMIT 1",
        reporter.as_uuid(),
        n - 1
    )
    .fetch_optional(exec)
    .await?)
}

/// One thing with everything that was said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    /// The first report; resolving takes any of them.
    pub id: Uuid,
    pub kind: Option<Kind>,
    /// As it was when it was reported first.
    pub title: String,
    pub body: String,
    pub path: String,
    pub author: Option<String>,
    pub author_is_suspended: bool,
    pub resolved_at: Option<OffsetDateTime>,
    pub resolved_by: Option<String>,
    /// The newest first, at most [`SAID_MAX`].
    pub said: Vec<Said>,
    pub reports: i64,
}

/// One report of a thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub by: Option<String>,
    pub reason: Reason,
    pub note: String,
    pub at: OffsetDateTime,
}

/// The reports of one thing that a list shows.
pub const SAID_MAX: i64 = 20;

/// The reported things, those that are open or those that are resolved,
/// the newest first.
pub async fn list(
    exec: impl PgExecutor<'_> + Copy,
    resolved: bool,
    (offset, limit): (i64, i64),
) -> Result<Vec<Reported>, DbError> {
    let things = sqlx::query!(
        r#"WITH things AS (
               SELECT kind, target_id, resolved_at, count(*) AS reports, max(created_at) AS newest,
                      (array_agg(id ORDER BY created_at, id))[1] AS first
               FROM content_reports WHERE (resolved_at IS NOT NULL) = $1
               GROUP BY kind, target_id, resolved_at
               ORDER BY resolved_at DESC, newest DESC, target_id OFFSET $2 LIMIT $3
           )
           SELECT f.id, f.kind, f.title, f.body, f.path, f.resolved_at, t.reports AS "reports!",
                  an.name::text AS author, (a.state = 'suspended') IS TRUE AS "is_suspended!",
                  bn.name::text AS resolved_by
           FROM things t JOIN content_reports f ON f.id = t.first
           LEFT JOIN users a ON a.id = f.author_id AND a.state <> 'deleted'
           LEFT JOIN namespaces an ON an.id = a.namespace_id
           LEFT JOIN users b ON b.id = f.resolved_by AND b.state <> 'deleted'
           LEFT JOIN namespaces bn ON bn.id = b.namespace_id
           ORDER BY t.resolved_at DESC, t.newest DESC, t.target_id"#,
        resolved,
        offset,
        limit
    )
    .fetch_all(exec)
    .await?;
    let ids: Vec<Uuid> = things.iter().map(|t| t.id).collect();
    let mut said = sqlx::query!(
        r#"SELECT f.id AS first, s.reason AS "reason!", s.note AS "note!", s.created_at AS "at!", s.by
           FROM content_reports f CROSS JOIN LATERAL (
               SELECT r.id, r.reason, r.note, r.created_at, n.name::text AS by
               FROM content_reports r
               LEFT JOIN users u ON u.id = r.reporter_id AND u.state <> 'deleted'
               LEFT JOIN namespaces n ON n.id = u.namespace_id
               WHERE r.kind = f.kind AND r.target_id = f.target_id
                 AND r.resolved_at IS NOT DISTINCT FROM f.resolved_at
               ORDER BY r.created_at DESC, r.id LIMIT $2
           ) s
           WHERE f.id = ANY($1) ORDER BY s.created_at DESC, s.id"#,
        &ids,
        SAID_MAX
    )
    .fetch_all(exec)
    .await?;
    Ok(things
        .into_iter()
        .map(|t| Reported {
            id: t.id,
            kind: Kind::parse(&t.kind),
            title: t.title,
            body: t.body,
            path: t.path,
            author: t.author,
            author_is_suspended: t.is_suspended,
            resolved_at: t.resolved_at,
            resolved_by: t.resolved_by,
            said: said
                .extract_if(.., |s| s.first == t.id)
                .map(|s| Said {
                    by: s.by,
                    reason: Reason::parse(&s.reason).unwrap_or(Reason::Other),
                    note: s.note,
                    at: s.at,
                })
                .collect(),
            reports: t.reports,
        })
        .collect())
}

/// How many things have reports that nobody has resolved.
pub async fn count_open(exec: impl PgExecutor<'_>) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(DISTINCT (kind, target_id)) AS "n!" FROM content_reports
           WHERE resolved_at IS NULL"#
    )
    .fetch_one(exec)
    .await?)
}

/// What was resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub kind: String,
    pub target: Uuid,
    pub path: String,
    pub reports: i64,
}

/// Resolves everything that's open about the thing a report is about.
/// `None` if the report doesn't exist or is resolved already.
pub async fn resolve(
    exec: impl PgExecutor<'_>,
    id: Uuid,
    by: UserId,
) -> Result<Option<Resolved>, DbError> {
    let row = sqlx::query!(
        r#"WITH done AS (
               UPDATE content_reports r SET resolved_at = now(), resolved_by = $2
               FROM content_reports about
               WHERE about.id = $1 AND about.resolved_at IS NULL
                 AND r.kind = about.kind AND r.target_id = about.target_id
                 AND r.resolved_at IS NULL
               RETURNING r.id, r.kind, r.target_id, r.path
           )
           SELECT kind, target_id, path, (SELECT count(*) FROM done) AS "reports!"
           FROM done WHERE id = $1"#,
        id,
        by.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|r| Resolved {
        kind: r.kind,
        target: r.target_id,
        path: r.path,
        reports: r.reports,
    }))
}

/// Deletes the reports that were resolved before, with their copies.
pub async fn forget_resolved(
    exec: impl PgExecutor<'_>,
    before: OffsetDateTime,
) -> Result<u64, DbError> {
    let done = sqlx::query!("DELETE FROM content_reports WHERE resolved_at < $1", before);
    Ok(done.execute(exec).await?.rows_affected())
}

/// How many open things an email to the administrators should name now: 0 if
/// they know of all reports already, or had an email within a day. Whoever
/// asks sends it; the caller holds a transaction, so that two reports at the
/// same moment don't send two.
pub async fn claim_email(tx: &mut sqlx::PgConnection) -> Result<i64, DbError> {
    sqlx::query!("SELECT pg_advisory_xact_lock(hashtext('content_reports_email'))")
        .execute(&mut *tx)
        .await?;
    let told = sqlx::query!(
        "UPDATE content_reports SET told_at = now()
         WHERE resolved_at IS NULL AND told_at IS NULL AND NOT EXISTS (
             SELECT 1 FROM content_reports WHERE told_at > now() - interval '1 day')"
    )
    .execute(&mut *tx)
    .await?;
    if told.rows_affected() == 0 {
        return Ok(0);
    }
    count_open(tx).await
}

/// The confirmed addresses of the administrators.
pub async fn admin_addresses(exec: impl PgExecutor<'_>) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT email::text AS "email!" FROM users
           WHERE is_admin AND kind = 'human' AND state = 'active' AND email_verified
             AND email IS NOT NULL
           ORDER BY id"#
    )
    .fetch_all(exec)
    .await?)
}
