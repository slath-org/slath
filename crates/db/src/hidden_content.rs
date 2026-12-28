// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hiding what an account and its bots have written.
//!
//! The texts move to a table of their own, and a note takes their place.
//! What nobody can find where it was needs no filter in any query.

use slath_core::ids::UserId;
use sqlx::PgExecutor;

use crate::DbError;

/// What stands in the place of a hidden text.
pub const NOTE: &str = "Hidden by an administrator";

/// Moves everything away that the person and their bots have written, closes
/// their open issues, and makes their repositories private: also those of
/// organizations that have no other owner. Returns how many things that were.
pub async fn hide(tx: &mut sqlx::PgConnection, person: UserId) -> Result<u64, DbError> {
    let person = person.as_uuid();
    let who = sqlx::query_scalar!(
        "SELECT id FROM users WHERE id = $1
         UNION SELECT id FROM users
         WHERE kind = 'bot' AND bot_owner_kind = 'user' AND bot_owner_id = $1",
        person
    )
    .fetch_all(&mut *tx)
    .await?;
    let who: Vec<uuid::Uuid> = who.into_iter().flatten().collect();
    let mut n = 0;
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'account', id, $1, jsonb_build_object('name', display_name)
             FROM users WHERE id = ANY($2)
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE users SET display_name = NULL, hidden_at = now(), updated_at = now()
         FROM old WHERE id = target_id",
        person,
        &who
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'issue', id, $1, jsonb_build_object('title', title, 'text', body)
             FROM issues WHERE author_id = ANY($2)
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE issues SET title = $3, body = $3,
                state_reason = CASE WHEN state = 'open' THEN 'not_planned' ELSE state_reason END,
                closed_at = CASE WHEN state = 'open' THEN now() ELSE closed_at END,
                state = 'closed'
         FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'merge_request', id, $1, jsonb_build_object('title', title, 'text', description)
             FROM merge_requests WHERE author_id = ANY($2)
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE merge_requests SET title = $3, description = $3 FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'comment', id, $1, jsonb_build_object('text', body)
             FROM comments WHERE author_id = ANY($2) AND deleted_at IS NULL
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE comments SET body = $3 FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // Neither approvals nor requests for changes count any more.
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'review', id, $1, jsonb_build_object('text', body, 'verdict', verdict)
             FROM mr_reviews WHERE reviewer_id = ANY($2)
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE mr_reviews SET body = $3,
                verdict = CASE WHEN deferred THEN verdict ELSE 'comment' END
         FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'review_comment', id, $1, jsonb_build_object('text', body)
             FROM mr_thread_comments WHERE author_id = ANY($2) AND deleted_at IS NULL
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE mr_thread_comments SET body = $3 FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // A brief keeps its items, since threads refer to them by number.
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'brief', id, $1, jsonb_build_object('items', items)
             FROM change_briefs WHERE author_id = ANY($2)
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE change_briefs SET items = (
             SELECT jsonb_agg(jsonb_build_object('kind', item->'kind', 'text', $3::text) ORDER BY nr)
             FROM jsonb_array_elements(items) WITH ORDINALITY AS i (item, nr))
         FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // The earlier titles of what they opened, whoever changed them, and the
    // titles they gave to anything else.
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'event', e.id, $1, e.data FROM timeline_events e
             WHERE e.kind = 'renamed' AND (e.actor_id = ANY($2)
                OR e.subject_id IN (SELECT id FROM issues WHERE author_id = ANY($2)
                                    UNION ALL
                                    SELECT id FROM merge_requests WHERE author_id = ANY($2)))
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE timeline_events SET data = data || jsonb_build_object('from', $3::text, 'to', $3::text)
         FROM old WHERE id = target_id",
        person,
        &who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += hide_reports(tx, person, &who).await?;
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'repository', r.id, $1, jsonb_build_object('visibility', r.visibility)
             FROM repositories r
             WHERE r.visibility <> 'private' AND r.namespace_id IN (SELECT slath_namespaces_of($1))
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE repositories SET visibility = 'private' FROM old WHERE id = target_id",
        person
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(n)
}

/// The same for what they wrote in private reports. A maintainer who is about
/// to publish one has to look again.
async fn hide_reports(
    tx: &mut sqlx::PgConnection,
    person: &uuid::Uuid,
    who: &[uuid::Uuid],
) -> Result<u64, DbError> {
    let mut n = sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'report', id, $1, jsonb_build_object('title', title, 'text', body)
             FROM reports WHERE reporter_id = ANY($2) AND state <> 'published'
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE reports SET title = $3, body = $3, version = version + 1
         FROM old WHERE id = target_id",
        person,
        who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'report_comment', id, $1, jsonb_build_object('text', body)
             FROM report_comments WHERE author_id = ANY($2) AND deleted_at IS NULL
             ON CONFLICT DO NOTHING RETURNING target_id),
         changed AS (
             UPDATE reports SET version = version + 1 WHERE id IN (
                 SELECT report_id FROM report_comments JOIN old ON id = target_id))
         UPDATE report_comments SET body = $3 FROM old WHERE id = target_id",
        person,
        who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    n += sqlx::query!(
        "WITH old AS (
             INSERT INTO hidden_content (kind, target_id, user_id, content)
             SELECT 'report_event', e.id, $1, e.data FROM report_events e
             WHERE e.kind = 'renamed' AND (e.actor_id = ANY($2)
                OR e.report_id IN (SELECT id FROM reports WHERE reporter_id = ANY($2)))
             ON CONFLICT DO NOTHING RETURNING target_id)
         UPDATE report_events SET data = jsonb_build_object('from', $3::text, 'to', $3::text)
         FROM old WHERE id = target_id",
        person,
        who,
        NOTE
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(n)
}

/// Moves everything back that was hidden with the person, except what has
/// been changed since. Closed issues stay closed.
pub async fn show(tx: &mut sqlx::PgConnection, person: UserId) -> Result<u64, DbError> {
    let person = person.as_uuid();
    sqlx::query!(
        "UPDATE users u SET display_name = coalesce(u.display_name, h.content->>'name'),
                hidden_at = NULL, updated_at = now()
         FROM hidden_content h WHERE h.user_id = $1 AND h.kind = 'account' AND h.target_id = u.id",
        person
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE issues i SET
                title = CASE WHEN i.title = $2 THEN h.content->>'title' ELSE i.title END,
                body = CASE WHEN i.body = $2 THEN h.content->>'text' ELSE i.body END
         FROM hidden_content h WHERE h.user_id = $1 AND h.kind = 'issue' AND h.target_id = i.id",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE merge_requests m SET hidden = false,
                title = CASE WHEN m.title = $2 THEN h.content->>'title' ELSE m.title END,
                description = CASE WHEN m.description = $2 THEN h.content->>'text'
                                   ELSE m.description END
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'merge_request' AND h.target_id = m.id",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE comments c SET body = h.content->>'text'
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'comment' AND h.target_id = c.id AND c.body = $2",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE mr_reviews r SET body = h.content->>'text', verdict = h.content->>'verdict'
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'review' AND h.target_id = r.id",
        person
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE mr_thread_comments c SET body = h.content->>'text'
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'review_comment' AND h.target_id = c.id AND c.body = $2",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE change_briefs b SET items = h.content->'items'
         FROM hidden_content h WHERE h.user_id = $1 AND h.kind = 'brief' AND h.target_id = b.id",
        person
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE timeline_events e SET data = h.content
         FROM hidden_content h WHERE h.user_id = $1 AND h.kind = 'event' AND h.target_id = e.id",
        person
    )
    .execute(&mut *tx)
    .await?;
    show_reports(tx, person).await?;
    // Unless somebody else owns it by now, who may have made it private for
    // a reason. Whoever changes its visibility decides for good, too.
    sqlx::query!(
        "UPDATE repositories r SET visibility = h.content->>'visibility'
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'repository' AND h.target_id = r.id
           AND r.namespace_id IN (SELECT slath_namespaces_of($1))",
        person
    )
    .execute(&mut *tx)
    .await?;
    let back = sqlx::query!("DELETE FROM hidden_content WHERE user_id = $1", person);
    Ok(back.execute(&mut *tx).await?.rows_affected())
}

async fn show_reports(tx: &mut sqlx::PgConnection, person: &uuid::Uuid) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE reports r SET version = version + 1,
                title = CASE WHEN r.title = $2 THEN h.content->>'title' ELSE r.title END,
                body = CASE WHEN r.body = $2 THEN h.content->>'text' ELSE r.body END
         FROM hidden_content h WHERE h.user_id = $1 AND h.kind = 'report' AND h.target_id = r.id
           AND r.state <> 'published'",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "WITH back AS (
             UPDATE report_comments c SET body = h.content->>'text'
             FROM hidden_content h
             WHERE h.user_id = $1 AND h.kind = 'report_comment' AND h.target_id = c.id AND c.body = $2
             RETURNING c.report_id)
         UPDATE reports SET version = version + 1 WHERE id IN (SELECT report_id FROM back)",
        person,
        NOTE
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE report_events e SET data = h.content
         FROM hidden_content h
         WHERE h.user_id = $1 AND h.kind = 'report_event' AND h.target_id = e.id",
        person
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Deletes what was hidden with the person, whose account is deleted, too.
pub async fn forget(exec: impl PgExecutor<'_>, person: UserId) -> Result<u64, DbError> {
    let gone = sqlx::query!(
        "DELETE FROM hidden_content WHERE user_id = $1",
        person.as_uuid()
    );
    Ok(gone.execute(exec).await?.rows_affected())
}

/// The open merge requests of a person and their bots: where they are, and
/// their numbers.
pub async fn open_merge_requests(
    exec: impl PgExecutor<'_>,
    person: UserId,
) -> Result<Vec<(String, String, i32)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT n.name::text AS "namespace!", r.name::text AS "repo!", m.number
           FROM merge_requests m JOIN users u ON u.id = m.author_id
           JOIN repositories r ON r.id = m.repo_id JOIN namespaces n ON n.id = r.namespace_id
           WHERE m.state = 'open' AND r.state <> 'deleting' AND (u.id = $1
              OR u.kind = 'bot' AND u.bot_owner_kind = 'user' AND u.bot_owner_id = $1)
           ORDER BY m.id"#,
        person.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    let place = rows.into_iter().map(|r| (r.namespace, r.repo, r.number));
    Ok(place.collect())
}

/// Takes the closed merge requests of hidden accounts away as a whole.
pub async fn hide_closed(exec: impl PgExecutor<'_>, person: UserId) -> Result<u64, DbError> {
    let done = sqlx::query!(
        "UPDATE merge_requests SET hidden = true
         WHERE state = 'closed' AND NOT hidden AND id IN (
             SELECT target_id FROM hidden_content WHERE user_id = $1 AND kind = 'merge_request')",
        person.as_uuid()
    );
    Ok(done.execute(exec).await?.rows_affected())
}

/// The numbers of a repository's hidden merge requests.
pub async fn merge_requests(
    exec: impl PgExecutor<'_>,
    repo: slath_core::ids::RepoId,
) -> Result<Vec<i32>, DbError> {
    let numbers = sqlx::query_scalar!(
        "SELECT number FROM merge_requests WHERE repo_id = $1 AND hidden",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(numbers)
}

/// Whether an account is hidden.
pub async fn is_hidden(exec: impl PgExecutor<'_>, user: UserId) -> Result<bool, DbError> {
    let hidden = sqlx::query_scalar!(
        r#"SELECT hidden_at IS NOT NULL AS "is_hidden!" FROM users WHERE id = $1"#,
        user.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(hidden.unwrap_or(false))
}

/// Every hidden account.
pub async fn accounts(exec: impl PgExecutor<'_>) -> Result<Vec<UserId>, DbError> {
    let ids = sqlx::query_scalar!("SELECT id FROM users WHERE hidden_at IS NOT NULL")
        .fetch_all(exec)
        .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}
