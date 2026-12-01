// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge requests' disclosures of AI involvement, and the repository
//! setting that requires them.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;

use crate::DbError;

/// A merge request's disclosure: each area's level and the tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disclosure {
    pub code: String,
    pub tests: String,
    pub docs: String,
    pub review: String,
    pub tools: Option<String>,
    /// Who gave it; `None` once their account is gone.
    pub author: Option<String>,
    pub origin: String,
    pub updated_at: time::OffsetDateTime,
}

/// What a disclosure says, as stored.
#[derive(Debug, Clone, Copy)]
pub struct Levels<'a> {
    pub code: &'a str,
    pub tests: &'a str,
    pub docs: &'a str,
    pub review: &'a str,
}

pub async fn get(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<Disclosure>, DbError> {
    let r = sqlx::query!(
        r#"SELECT d.code, d.tests, d.docs, d.review, d.tools, n.name::text AS author, d.origin, d.updated_at
           FROM mr_ai_disclosures d
           LEFT JOIN users u ON u.id = d.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE d.mr_id = $1"#,
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(r.map(|r| Disclosure {
        code: r.code,
        tests: r.tests,
        docs: r.docs,
        review: r.review,
        tools: r.tools,
        author: r.author,
        origin: r.origin,
        updated_at: r.updated_at,
    }))
}

/// Gives or replaces `mr`'s disclosure.
pub async fn put(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    l: Levels<'_>,
    tools: Option<&str>,
    (author, origin): (UserId, &str),
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_ai_disclosures (mr_id, code, tests, docs, review, tools, author_id, origin)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (mr_id) DO UPDATE SET code = $2, tests = $3, docs = $4, review = $5,
             tools = $6, author_id = $7, origin = $8, updated_at = now()",
        mr.as_uuid(),
        l.code,
        l.tests,
        l.docs,
        l.review,
        tools,
        author.as_uuid(),
        origin
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The repository's `ai_disclosure`: `optional`, `outside`, or `everyone`.
pub async fn setting(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<String, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT ai_disclosure FROM repositories WHERE id = $1",
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?)
}

pub async fn set_setting(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    value: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE repositories SET ai_disclosure = $2 WHERE id = $1",
        repo.as_uuid(),
        value
    )
    .execute(exec)
    .await?;
    Ok(())
}
