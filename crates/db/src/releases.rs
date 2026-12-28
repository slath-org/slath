// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Releases of repositories, and their files.

use slath_core::ids::{ReleaseId, RepoId, UserId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: ReleaseId,
    pub tag: String,
    /// What the tag pointed to when the release was made, and the commit
    /// that leads to.
    pub tag_oid: String,
    pub commit_oid: String,
    pub title: String,
    pub notes: String,
    pub origin: Origin,
    pub is_prerelease: bool,
    /// `draft`, `published`, or `withdrawn`.
    pub state: String,
    pub version: i32,
    pub author: Option<String>,
    pub created_at: OffsetDateTime,
    pub published_at: Option<OffsetDateTime>,
    pub published_by: Option<String>,
    pub published_run: Option<i32>,
    pub corrected_at: Option<OffsetDateTime>,
    pub corrected_by: Option<String>,
    pub withdrawn_at: Option<OffsetDateTime>,
    pub withdrawn_by: Option<String>,
    pub withdrawn_reason: Option<String>,
}

macro_rules! query_releases {
    ($rest:literal, $($arg:expr),*) => {
        sqlx::query!(
            r#"SELECT r.id, r.tag, r.tag_oid, r.commit_oid, r.title, r.notes, r.origin, r.is_prerelease,
                 r.state, r.version, r.created_at, r.published_at, r.published_run, r.corrected_at,
                 r.withdrawn_at, r.withdrawn_reason,
                 (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                  WHERE u.id = r.author_id) AS author,
                 (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                  WHERE u.id = r.published_by) AS published_by,
                 (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                  WHERE u.id = r.corrected_by) AS corrected_by,
                 (SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
                  WHERE u.id = r.withdrawn_by) AS withdrawn_by
               FROM releases r "# + $rest,
            $($arg),*
        )
    };
}

macro_rules! release {
    ($r:expr) => {
        Release {
            id: ReleaseId::from_uuid($r.id),
            tag: $r.tag,
            tag_oid: $r.tag_oid,
            commit_oid: $r.commit_oid,
            title: $r.title,
            notes: $r.notes,
            origin: crate::origin(&$r.origin),
            is_prerelease: $r.is_prerelease,
            state: $r.state,
            version: $r.version,
            author: $r.author,
            created_at: $r.created_at,
            published_at: $r.published_at,
            published_by: $r.published_by,
            published_run: $r.published_run,
            corrected_at: $r.corrected_at,
            corrected_by: $r.corrected_by,
            withdrawn_at: $r.withdrawn_at,
            withdrawn_by: $r.withdrawn_by,
            withdrawn_reason: $r.withdrawn_reason,
        }
    };
}

pub async fn get(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    id: ReleaseId,
) -> Result<Option<Release>, DbError> {
    let row = query_releases!(
        "WHERE r.repo_id = $1 AND r.id = $2",
        repo.as_uuid(),
        id.as_uuid()
    );
    Ok(row.fetch_optional(exec).await?.map(|r| release!(r)))
}

pub async fn of_tag(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    tag: &str,
) -> Result<Option<Release>, DbError> {
    let row = query_releases!("WHERE r.repo_id = $1 AND r.tag = $2", repo.as_uuid(), tag);
    Ok(row.fetch_optional(exec).await?.map(|r| release!(r)))
}

/// The newest published release that isn't a prerelease.
pub async fn latest(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<Option<Release>, DbError> {
    let row = query_releases!(
        "WHERE r.repo_id = $1 AND r.state = 'published' AND NOT r.is_prerelease
           AND (r.state = 'draft') = false
         ORDER BY coalesce(r.published_at, r.created_at) DESC, r.id DESC LIMIT 1",
        repo.as_uuid()
    );
    Ok(row.fetch_optional(exec).await?.map(|r| release!(r)))
}

/// What a feed says of a published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: ReleaseId,
    pub tag: String,
    pub title: String,
    pub is_prerelease: bool,
    pub published_at: OffsetDateTime,
}

/// The published releases, the newest first.
pub async fn feed(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    prereleases: bool,
    limit: i64,
) -> Result<Vec<Entry>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT id, tag, title, is_prerelease, published_at AS "published_at!"
           FROM releases
           WHERE repo_id = $1 AND (state = 'draft') = false AND state = 'published'
             AND ($2 OR NOT is_prerelease)
           ORDER BY coalesce(published_at, created_at) DESC, id DESC LIMIT $3"#,
        repo.as_uuid(),
        prereleases,
        limit
    );
    let rows = rows.fetch_all(exec).await?.into_iter();
    let entry = rows.map(|row| Entry {
        id: ReleaseId::from_uuid(row.id),
        tag: row.tag,
        title: row.title,
        is_prerelease: row.is_prerelease,
        published_at: row.published_at,
    });
    Ok(entry.collect())
}

/// Which of these tags have a release, and its state.
pub async fn states(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    tags: &[String],
) -> Result<Vec<(String, String)>, DbError> {
    let rows = sqlx::query!(
        "SELECT tag, state FROM releases WHERE repo_id = $1 AND tag = ANY($2)",
        repo.as_uuid(),
        tags
    );
    let rows = rows.fetch_all(exec).await?.into_iter();
    Ok(rows.map(|row| (row.tag, row.state)).collect())
}

/// Drafts, or all others, the newest first.
pub async fn page(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    drafts: bool,
    (offset, limit): (i64, i64),
) -> Result<Vec<Release>, DbError> {
    let rows = query_releases!(
        "WHERE r.repo_id = $1 AND (r.state = 'draft') = $2
         ORDER BY coalesce(r.published_at, r.created_at) DESC, r.id DESC OFFSET $3 LIMIT $4",
        repo.as_uuid(),
        drafts,
        offset,
        limit
    );
    let rows = rows.fetch_all(exec).await?.into_iter();
    Ok(rows.map(|r| release!(r)).collect())
}

/// The number of a running job's run, and whether only people have had a
/// part in its code, no bots.
pub async fn job(exec: impl PgExecutor<'_>, id: Uuid) -> Result<Option<(i32, bool)>, DbError> {
    let row = sqlx::query!(
        r#"SELECT r.number, r.vouched_by IS NOT NULL AND NOT EXISTS (
                 SELECT FROM unnest(r.vouched_by) AS v (id) LEFT JOIN users u ON u.id = v.id
                 WHERE u.kind IS DISTINCT FROM 'human') AS "is_of_people!"
           FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
           WHERE j.id = $1 AND j.state = 'running'"#,
        id
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| (row.number, row.is_of_people)))
}

/// A draft to create.
#[derive(Debug)]
pub struct NewRelease<'a> {
    pub id: ReleaseId,
    pub repo: RepoId,
    pub tag: &'a str,
    pub tag_oid: &'a str,
    pub commit_oid: &'a str,
    pub title: &'a str,
    pub notes: &'a str,
    pub origin: Origin,
    pub is_prerelease: bool,
    pub author: Option<UserId>,
}

/// Whether the draft was created: a tag has only one release.
pub async fn insert(exec: impl PgExecutor<'_>, new: &NewRelease<'_>) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "INSERT INTO releases (id, repo_id, tag, tag_oid, commit_oid, title, notes, origin,
             is_prerelease, state, author_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'draft', $10)
         ON CONFLICT (repo_id, tag) DO NOTHING",
        new.id.as_uuid(),
        new.repo.as_uuid(),
        new.tag,
        new.tag_oid,
        new.commit_oid,
        new.title,
        new.notes,
        new.origin.as_str(),
        new.is_prerelease,
        new.author.map(|id| *id.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// State and version of a release, which nobody else changes until the
/// transaction ends.
pub async fn lock(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    id: ReleaseId,
) -> Result<Option<(String, i32)>, DbError> {
    let row = sqlx::query!(
        "SELECT state, version FROM releases WHERE repo_id = $1 AND id = $2 FOR UPDATE",
        repo.as_uuid(),
        id.as_uuid()
    );
    let row = row.fetch_optional(exec).await?;
    Ok(row.map(|row| (row.state, row.version)))
}

/// What to change of a release.
#[derive(Debug)]
pub struct Texts<'a> {
    pub title: &'a str,
    pub notes: &'a str,
    pub origin: Origin,
    pub is_prerelease: bool,
}

/// Changes the texts. For one that's published it's written down who did,
/// and it stays what it is.
pub async fn update(
    exec: impl PgExecutor<'_>,
    id: ReleaseId,
    new: &Texts<'_>,
    by: Option<UserId>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE releases SET title = $2, notes = $3,
             origin = CASE WHEN title IS DISTINCT FROM $2 OR notes IS DISTINCT FROM $3
                 THEN slath_origin_least(origin, $4) ELSE origin END,
             is_prerelease = CASE WHEN state = 'draft' THEN $5 ELSE is_prerelease END,
             version = version + 1,
             corrected_at = CASE WHEN state = 'draft' THEN NULL ELSE now() END,
             corrected_by = CASE WHEN state = 'draft' THEN NULL ELSE $6::uuid END
         WHERE id = $1",
        id.as_uuid(),
        new.title,
        new.notes,
        new.origin.as_str(),
        new.is_prerelease,
        by.map(|id| *id.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Publishes a draft for a person, or for the job of a run.
pub async fn publish(
    exec: impl PgExecutor<'_>,
    id: ReleaseId,
    by: Option<UserId>,
    run: Option<i32>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE releases SET state = 'published', published_at = now(), published_by = $2,
             published_run = $3
         WHERE id = $1 AND state = 'draft'",
        id.as_uuid(),
        by.map(|id| *id.as_uuid()),
        run
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Withdraws a published release. Its files are let go of.
pub async fn withdraw(
    conn: &mut sqlx::PgConnection,
    id: ReleaseId,
    by: UserId,
    reason: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE releases SET state = 'withdrawn', withdrawn_at = now(), withdrawn_by = $2,
             withdrawn_reason = $3
         WHERE id = $1 AND state = 'published'",
        id.as_uuid(),
        by.as_uuid(),
        reason
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE release_assets SET blob_sha256 = NULL WHERE release_id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn delete_draft(exec: impl PgExecutor<'_>, id: ReleaseId) -> Result<(), DbError> {
    sqlx::query!(
        "DELETE FROM releases WHERE id = $1 AND state = 'draft'",
        id.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub release: ReleaseId,
    pub name: String,
    pub sha256: String,
    pub size: i64,
    /// Whether it's still there.
    pub is_kept: bool,
}

/// The files of these releases, by name.
pub async fn assets(
    exec: impl PgExecutor<'_>,
    releases: &[ReleaseId],
) -> Result<Vec<Asset>, DbError> {
    let ids: Vec<Uuid> = releases.iter().map(|id| *id.as_uuid()).collect();
    let rows = sqlx::query!(
        r#"SELECT release_id, name, sha256, size_bytes, blob_sha256 IS NOT NULL AS "is_kept!"
           FROM release_assets WHERE release_id = ANY($1) ORDER BY release_id, lower(name)"#,
        &ids
    );
    let rows = rows.fetch_all(exec).await?.into_iter();
    Ok(rows
        .map(|r| Asset {
            release: ReleaseId::from_uuid(r.release_id),
            name: r.name,
            sha256: r.sha256,
            size: r.size_bytes,
            is_kept: r.is_kept,
        })
        .collect())
}

/// Adds a file to a draft, whose row the caller holds. Whether it was added:
/// there may be one with that name.
pub async fn add_asset(
    conn: &mut sqlx::PgConnection,
    release: ReleaseId,
    (name, sha256, size): (&str, &str, i64),
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "INSERT INTO release_assets (id, release_id, name, sha256, size_bytes, blob_sha256)
         VALUES ($1, $2, $3, $4, $5, $4) ON CONFLICT (release_id, lower(name)) DO NOTHING",
        Uuid::now_v7(),
        release.as_uuid(),
        name,
        sha256,
        size
    )
    .execute(&mut *conn)
    .await?;
    let is_new = done.rows_affected() > 0;
    if is_new {
        touch(conn, release).await?;
    }
    Ok(is_new)
}

/// Removes a file of a draft, whose row the caller holds.
pub async fn remove_asset(
    conn: &mut sqlx::PgConnection,
    release: ReleaseId,
    name: &str,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM release_assets WHERE release_id = $1 AND name = $2",
        release.as_uuid(),
        name
    )
    .execute(&mut *conn)
    .await?;
    let was_there = done.rows_affected() > 0;
    if was_there {
        touch(conn, release).await?;
    }
    Ok(was_there)
}

async fn touch(conn: &mut sqlx::PgConnection, release: ReleaseId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE releases SET version = version + 1 WHERE id = $1",
        release.as_uuid()
    )
    .execute(conn)
    .await?;
    Ok(())
}
