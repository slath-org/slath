// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Private reports of security problems.
//!
//! They have tables of their own, so that no query about issues, comments,
//! or attachments can find one. Who may see a report is up to the caller.

use serde_json::Value;
use slath_core::ids::{RepoId, ReportId, UserId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub id: ReportId,
    pub reporter_id: Option<UserId>,
    pub reporter: Option<String>,
    pub title: String,
    pub body: String,
    pub origin: Origin,
    /// `open`, `closed`, or `published`.
    pub state: String,
    /// Why it's closed.
    pub state_reason: Option<String>,
    /// The number of the issue it has become.
    pub issue: Option<i32>,
    pub edited_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    /// Goes up with every change of its texts, comments, and files.
    pub version: i32,
    /// Without the deleted ones.
    pub comments: i64,
}

macro_rules! query_reports {
    ($rest:literal, $($arg:expr),*) => {
        sqlx::query!(
            r#"SELECT r.id, r.reporter_id, r.title, r.body, r.origin, r.state, r.state_reason,
                 r.edited_at, r.created_at, r.updated_at, r.version,
                 (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                  WHERE u.id = r.reporter_id AND u.state <> 'deleted') AS reporter,
                 (SELECT i.number FROM issues i WHERE i.id = r.issue_id) AS issue,
                 (SELECT count(*) FROM report_comments c
                  WHERE c.report_id = r.id AND c.deleted_at IS NULL) AS "comments!"
               FROM reports r "# + $rest,
            $($arg),*
        )
    };
}

macro_rules! report {
    ($r:expr) => {
        Report {
            id: ReportId::from_uuid($r.id),
            reporter_id: $r.reporter_id.map(UserId::from_uuid),
            reporter: $r.reporter,
            title: $r.title,
            body: $r.body,
            origin: crate::origin(&$r.origin),
            state: $r.state,
            state_reason: $r.state_reason,
            issue: $r.issue,
            edited_at: $r.edited_at,
            created_at: $r.created_at,
            updated_at: $r.updated_at,
            version: $r.version,
            comments: $r.comments,
        }
    };
}

pub async fn get(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    id: ReportId,
) -> Result<Option<Report>, DbError> {
    let row = query_reports!(
        "WHERE r.repo_id = $1 AND r.id = $2",
        repo.as_uuid(),
        id.as_uuid()
    );
    Ok(row.fetch_optional(exec).await?.map(|r| report!(r)))
}

/// Whose reports to list: everybody's, or those that somebody filed or was
/// added to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    All,
    Of(UserId),
}

impl Whose {
    fn user(self) -> Option<Uuid> {
        match self {
            Self::All => None,
            Self::Of(u) => Some(*u.as_uuid()),
        }
    }
}

/// Reports, the last changed first.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    whose: Whose,
    is_open: bool,
    (offset, limit): (i64, i64),
) -> Result<Vec<Report>, DbError> {
    let rows = query_reports!(
        "WHERE r.repo_id = $1 AND (r.state = 'open') = $3
           AND ($2::uuid IS NULL OR r.reporter_id = $2
                OR EXISTS (SELECT 1 FROM report_people p WHERE p.report_id = r.id AND p.user_id = $2))
         ORDER BY r.updated_at DESC, r.id OFFSET $4 LIMIT $5",
        repo.as_uuid(),
        whose.user(),
        is_open,
        offset,
        limit
    );
    let rows = rows.fetch_all(exec).await?;
    Ok(rows.into_iter().map(|r| report!(r)).collect())
}

/// How many are open, and how many aren't.
pub async fn counts(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    whose: Whose,
) -> Result<(i64, i64), DbError> {
    let r = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE r.state = 'open') AS "open!",
                  count(*) FILTER (WHERE r.state <> 'open') AS "rest!"
           FROM reports r
           WHERE r.repo_id = $1
             AND ($2::uuid IS NULL OR r.reporter_id = $2
                  OR EXISTS (SELECT 1 FROM report_people p WHERE p.report_id = r.id AND p.user_id = $2))"#,
        repo.as_uuid(),
        whose.user()
    )
    .fetch_one(exec)
    .await?;
    Ok((r.open, r.rest))
}

/// When the account filed its `n`th newest report, in any repository.
pub async fn nth_newest_of(
    exec: impl PgExecutor<'_>,
    reporter: UserId,
    n: i64,
) -> Result<Option<OffsetDateTime>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT created_at FROM reports WHERE reporter_id = $1
         ORDER BY created_at DESC OFFSET $2 LIMIT 1",
        reporter.as_uuid(),
        n - 1
    )
    .fetch_optional(exec)
    .await?)
}

/// Turns the private reports of a repository on or off. False if nothing
/// changed.
pub async fn turn(exec: impl PgExecutor<'_>, repo: RepoId, on: bool) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE repositories SET private_reports = $2, updated_at = now()
         WHERE id = $1 AND private_reports <> $2",
        repo.as_uuid(),
        on
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What somebody writes: a title and a text, and who wrote them.
#[derive(Debug, Clone, Copy)]
pub struct Text<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub origin: Origin,
}

pub async fn insert(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    reporter: UserId,
    text: Text<'_>,
) -> Result<ReportId, DbError> {
    let id = Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO reports (id, repo_id, reporter_id, title, body, origin)
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        repo.as_uuid(),
        reporter.as_uuid(),
        text.title,
        text.body,
        text.origin.as_str()
    )
    .execute(exec)
    .await?;
    Ok(ReportId::from_uuid(id))
}

/// The state and version of a report, which nobody else changes until the
/// transaction ends.
pub async fn lock(
    tx: &mut sqlx::PgConnection,
    id: ReportId,
) -> Result<Option<(String, i32)>, DbError> {
    let row = sqlx::query!(
        "SELECT state, version FROM reports WHERE id = $1 FOR UPDATE",
        id.as_uuid()
    )
    .fetch_optional(tx)
    .await?;
    Ok(row.map(|r| (r.state, r.version)))
}

pub async fn set_text(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    text: Text<'_>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE reports SET title = $2, body = $3, origin = slath_origin_least(origin, $4),
           edited_at = now(), updated_at = now(), version = version + 1
         WHERE id = $1",
        id.as_uuid(),
        text.title,
        text.body,
        text.origin.as_str()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Closes a report for `reason`, or opens it again without one.
pub async fn set_closed(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    reason: Option<&str>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE reports SET state = CASE WHEN $2::text IS NULL THEN 'open' ELSE 'closed' END,
           state_reason = $2, updated_at = now()
         WHERE id = $1 AND state <> 'published'",
        id.as_uuid(),
        reason
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Its comments or files have changed.
pub async fn touch(exec: impl PgExecutor<'_>, id: ReportId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE reports SET updated_at = now(), version = version + 1 WHERE id = $1",
        id.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Somebody a maintainer has added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: UserId,
    pub name: String,
    pub added_at: OffsetDateTime,
}

pub async fn people(exec: impl PgExecutor<'_>, id: ReportId) -> Result<Vec<Person>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT p.user_id, n.name::text AS "name!", p.added_at
           FROM report_people p JOIN users u ON u.id = p.user_id AND u.state <> 'deleted'
           JOIN namespaces n ON n.id = u.namespace_id
           WHERE p.report_id = $1 ORDER BY lower(n.name::text)"#,
        id.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Person {
            id: UserId::from_uuid(r.user_id),
            name: r.name,
            added_at: r.added_at,
        })
        .collect())
}

pub async fn is_added(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    user: UserId,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM report_people WHERE report_id = $1 AND user_id = $2) AS "is!""#,
        id.as_uuid(),
        user.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

/// Adds somebody. False if they had been added before.
pub async fn add_person(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    user: UserId,
    by: UserId,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "INSERT INTO report_people (report_id, user_id, added_by) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
        id.as_uuid(),
        user.as_uuid(),
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes somebody. False if they weren't there.
pub async fn remove_person(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    user: UserId,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM report_people WHERE report_id = $1 AND user_id = $2",
        id.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: Uuid,
    pub author_id: Option<UserId>,
    pub author: Option<String>,
    pub is_bot: bool,
    /// Empty once it's deleted.
    pub body: String,
    pub origin: Origin,
    pub edited_at: Option<OffsetDateTime>,
    pub deleted_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// The comments of a report, the oldest first.
pub async fn comments(exec: impl PgExecutor<'_>, id: ReportId) -> Result<Vec<Comment>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT c.id, c.author_id, n.name::text AS "author?", coalesce(u.kind = 'bot', false) AS "is_bot!",
                  c.body, c.origin, c.edited_at, c.deleted_at, c.created_at
           FROM report_comments c
           LEFT JOIN users u ON u.id = c.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE c.report_id = $1 ORDER BY c.created_at, c.id"#,
        id.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|c| Comment {
            id: c.id,
            author_id: c.author_id.map(UserId::from_uuid),
            author: c.author,
            is_bot: c.is_bot,
            body: c.body,
            origin: crate::origin(&c.origin),
            edited_at: c.edited_at,
            deleted_at: c.deleted_at,
            created_at: c.created_at,
        })
        .collect())
}

pub async fn insert_comment(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    author: UserId,
    body: &str,
    origin: Origin,
) -> Result<Uuid, DbError> {
    let comment = Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO report_comments (id, report_id, author_id, body, origin) VALUES ($1, $2, $3, $4, $5)",
        comment,
        id.as_uuid(),
        author.as_uuid(),
        body,
        origin.as_str()
    )
    .execute(exec)
    .await?;
    Ok(comment)
}

/// Replaces a comment's text. False if its author isn't this one, or if it's
/// deleted.
pub async fn edit_comment(
    exec: impl PgExecutor<'_>,
    (id, comment): (ReportId, Uuid),
    author: UserId,
    body: &str,
    origin: Origin,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE report_comments SET body = $4, origin = slath_origin_least(origin, $5), edited_at = now()
         WHERE report_id = $1 AND id = $2 AND author_id = $3 AND deleted_at IS NULL",
        id.as_uuid(),
        comment,
        author.as_uuid(),
        body,
        origin.as_str()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Deletes a comment and its text. False if its author isn't this one, or if
/// it's gone already.
pub async fn delete_comment(
    exec: impl PgExecutor<'_>,
    (id, comment): (ReportId, Uuid),
    author: UserId,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE report_comments SET body = '', deleted_at = now()
         WHERE report_id = $1 AND id = $2 AND author_id = $3 AND deleted_at IS NULL",
        id.as_uuid(),
        comment,
        author.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub actor: Option<String>,
    /// `closed`, `reopened`, `renamed`, `person_added`, or `person_removed`.
    pub kind: String,
    pub data: Value,
    pub created_at: OffsetDateTime,
}

pub async fn events(exec: impl PgExecutor<'_>, id: ReportId) -> Result<Vec<Event>, DbError> {
    Ok(sqlx::query_as!(
        Event,
        r#"SELECT (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                   WHERE u.id = e.actor_id AND u.state <> 'deleted') AS actor,
                  e.kind, e.data, e.created_at
           FROM report_events e WHERE e.report_id = $1 ORDER BY e.created_at, e.id"#,
        id.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

pub async fn insert_event(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    actor: UserId,
    kind: &str,
    data: &Value,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO report_events (id, report_id, actor_id, kind, data) VALUES ($1, $2, $3, $4, $5)",
        Uuid::now_v7(),
        id.as_uuid(),
        actor.as_uuid(),
        kind,
        data
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Makes an issue of a report: its texts, comments, files, and what happened
/// to it, with who did it and when. Deleted comments and the people who were
/// added stay behind. Of the report only what leads to the issue is left.
pub async fn publish(
    tx: &mut sqlx::PgConnection,
    repo: RepoId,
    id: ReportId,
    number: i32,
    by: UserId,
) -> Result<Uuid, DbError> {
    let issue = Uuid::now_v7();
    // Files keep their IDs, but not where they are.
    let files = format!("/reports/{id}/files/");
    sqlx::query!(
        "INSERT INTO issues (id, repo_id, number, author_id, title, body, origin, state, state_reason,
                             closed_at, created_at)
         SELECT $1, repo_id, $3, reporter_id, title, replace(body, $4, '/attachments/'), origin, state,
                CASE state_reason WHEN 'fixed' THEN 'completed' WHEN 'duplicate' THEN 'duplicate'
                                  WHEN 'not_a_problem' THEN 'not_planned' WHEN 'withdrawn' THEN 'not_planned' END,
                CASE state WHEN 'closed' THEN updated_at END, created_at
         FROM reports WHERE id = $2 AND state <> 'published'",
        issue,
        id.as_uuid(),
        number,
        files
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO comments (id, repo_id, subject_kind, subject_id, author_id, body, origin, edited_at, created_at)
         SELECT id, $3, 'issue', $1, author_id, replace(body, $4, '/attachments/'), origin, edited_at, created_at
         FROM report_comments WHERE report_id = $2 AND deleted_at IS NULL",
        issue,
        id.as_uuid(),
        repo.as_uuid(),
        files
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO timeline_events (id, repo_id, subject_kind, subject_id, actor_id, kind, data, created_at)
         SELECT id, $3, 'issue', $1, actor_id, kind, data, created_at
         FROM report_events WHERE report_id = $2 AND kind IN ('closed', 'reopened', 'renamed')",
        issue,
        id.as_uuid(),
        repo.as_uuid()
    )
    .execute(&mut *tx)
    .await?;
    let nothing = Value::Object(serde_json::Map::new());
    crate::issues::insert_event(
        &mut *tx,
        repo,
        "issue",
        issue,
        Some(by),
        "disclosed",
        &nothing,
    )
    .await?;
    sqlx::query!(
        "INSERT INTO attachments (id, repo_id, uploader_id, blob_sha256, filename, content_type, size_bytes,
                                  animated, created_at)
         SELECT id, $2, uploader_id, blob_sha256, filename, content_type, size_bytes, animated, created_at
         FROM report_files WHERE report_id = $1",
        id.as_uuid(),
        repo.as_uuid()
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE reports SET state = 'published', state_reason = NULL, issue_id = $2, title = '-', body = '',
           updated_at = now()
         WHERE id = $1",
        id.as_uuid(),
        issue
    )
    .execute(&mut *tx)
    .await?;
    let id = id.as_uuid();
    sqlx::query!("DELETE FROM report_files WHERE report_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM report_comments WHERE report_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM report_events WHERE report_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "DELETE FROM notifications WHERE subject_kind = 'report' AND subject_id = $1",
        id
    )
    .execute(&mut *tx)
    .await?;
    Ok(issue)
}

/// A file of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub id: Uuid,
    pub sha256: String,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub is_animated: bool,
}

pub async fn insert_file(
    exec: impl PgExecutor<'_>,
    id: ReportId,
    uploader: UserId,
    file: &File,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO report_files (id, report_id, uploader_id, blob_sha256, filename, content_type, size_bytes, animated)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        file.id,
        id.as_uuid(),
        uploader.as_uuid(),
        file.sha256,
        file.filename,
        file.content_type,
        file.size,
        file.is_animated
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn files(exec: impl PgExecutor<'_>, id: ReportId) -> Result<Vec<File>, DbError> {
    Ok(sqlx::query_as!(
        File,
        "SELECT id, blob_sha256 AS sha256, filename, content_type, size_bytes AS size, animated AS is_animated
         FROM report_files f WHERE report_id = $1
           AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = f.uploader_id AND u.hidden_at IS NOT NULL)
         ORDER BY created_at, id",
        id.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}
