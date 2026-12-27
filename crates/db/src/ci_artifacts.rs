// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI jobs keep: files for people and for later jobs of the run.

use slath_core::ids::{RepoId, RunId, RunnerId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;
use crate::ci_runs::job_id;

/// A copy of an image that pages can show.
#[derive(Debug, Clone)]
pub struct Picture {
    pub sha256: String,
    /// In pixels.
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone)]
pub struct Artifact {
    pub id: Uuid,
    pub name: String,
    /// The name of the file if it's just one; otherwise it's a ZIP file.
    pub file: Option<String>,
    pub sha256: String,
    pub size: i64,
    pub preview: Option<Picture>,
    /// The job that made it, as in [`job_id`].
    pub job: String,
    pub job_name: String,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

/// The artifacts of an attempt of a run by name, or just one of them. Those
/// of jobs that didn't run again count for later attempts too.
pub async fn list(
    exec: impl PgExecutor<'_>,
    (run, attempt): (RunId, i32),
    name: Option<&str>,
) -> Result<Vec<Artifact>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.name, a.file, a.sha256, a.size_bytes, a.preview_sha256,
             a.preview_width, a.preview_height, a.created_at, a.expires_at,
             j.key, j.position, j.matrix IS NOT NULL AS "has_matrix!", j.name AS job_name
         FROM ci_artifacts a JOIN ci_jobs j ON j.id = a.job_id
         WHERE a.run_id = $1 AND a.name = COALESCE($2, a.name) AND a.expires_at > now()
             AND j.run_attempt <= $3 AND (j.replaced_in IS NULL OR j.replaced_in > $3)
         ORDER BY a.name"#,
        run.as_uuid(),
        name,
        attempt
    )
    .fetch_all(exec)
    .await?;
    let rows = rows.into_iter().map(|row| Artifact {
        id: row.id,
        name: row.name,
        file: row.file,
        sha256: row.sha256,
        size: row.size_bytes,
        preview: match (row.preview_sha256, row.preview_width, row.preview_height) {
            (Some(sha256), Some(width), Some(height)) => Some(Picture {
                sha256,
                width,
                height,
            }),
            _ => None,
        },
        job: job_id((&row.key, row.position), row.has_matrix),
        job_name: row.job_name,
        created_at: row.created_at,
        expires_at: row.expires_at,
    });
    Ok(rows.collect())
}

/// The job behind a task that a runner works on.
#[derive(Debug, Clone, Copy)]
pub struct Holder {
    pub job: Uuid,
    pub run: RunId,
    pub repo: RepoId,
    pub is_external: bool,
}

/// Nothing if the task isn't this runner's or has ended.
pub async fn holder(
    exec: impl PgExecutor<'_>,
    task: Uuid,
    runner: RunnerId,
) -> Result<Option<Holder>, DbError> {
    let row = sqlx::query!(
        r#"SELECT id, run_id, repo_id, trust = 'external' AS "is_external!" FROM ci_jobs
         WHERE task_id = $1 AND runner_id = $2 AND finished_at IS NULL"#,
        task,
        runner.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|row| Holder {
        job: row.id,
        run: RunId::from_uuid(row.run_id),
        repo: RepoId::from_uuid(row.repo_id),
        is_external: row.is_external,
    }))
}

/// Lets only one upload to a repository at a time count what's there.
pub async fn lock_repo(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci_artifacts:' || $1::text, 0))",
        repo.to_string()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// How many artifacts a run has, and how many bytes all of the repository.
pub async fn used(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    run: RunId,
) -> Result<(i64, i64), DbError> {
    let row = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE run_id = $2) AS "count!",
             COALESCE(sum(size_bytes), 0)::bigint AS "bytes!"
         FROM ci_artifacts WHERE repo_id = $1"#,
        repo.as_uuid(),
        run.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok((row.count, row.bytes))
}

/// How many artifacts a repository has, and how many bytes.
pub async fn all(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(i64, i64), DbError> {
    let row = sqlx::query!(
        r#"SELECT count(*) AS "count!", COALESCE(sum(size_bytes), 0)::bigint AS "bytes!"
         FROM ci_artifacts WHERE repo_id = $1 AND expires_at > now()"#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok((row.count, row.bytes))
}

/// Removes the oldest artifacts of a repository until it has `bytes` less,
/// if there are that many of runs that have ended. Those of external runs
/// don't push out others. Returns the names of files that may not be needed
/// anymore.
pub async fn make_room(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    bytes: i64,
    is_external: bool,
) -> Result<Vec<String>, DbError> {
    let gone = sqlx::query!(
        r#"WITH oldest AS (
             SELECT a.id, (sum(a.size_bytes) OVER (ORDER BY a.created_at, a.id))::bigint - a.size_bytes AS before
             FROM ci_artifacts a JOIN workflow_runs r ON r.id = a.run_id
             WHERE a.repo_id = $1 AND r.finished_at IS NOT NULL
               AND (NOT $3 OR r.trust = 'external'))
         DELETE FROM ci_artifacts a USING oldest
         WHERE a.id = oldest.id AND oldest.before < $2
         RETURNING a.sha256, a.preview_sha256"#,
        repo.as_uuid(),
        bytes,
        is_external
    )
    .fetch_all(exec)
    .await?;
    let gone = gone.into_iter();
    Ok(gone
        .flat_map(|row| [Some(row.sha256), row.preview_sha256])
        .flatten()
        .collect())
}

pub struct New<'a> {
    pub by: Holder,
    pub name: &'a str,
    pub file: Option<&'a str>,
    pub sha256: &'a str,
    pub size: i64,
    pub preview: Option<&'a Picture>,
    pub days: i32,
}

pub async fn insert(exec: impl PgExecutor<'_>, new: &New<'_>) -> Result<Uuid, DbError> {
    let id = Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO ci_artifacts
             (id, repo_id, run_id, job_id, name, file, sha256, size_bytes, expires_at,
              preview_sha256, preview_width, preview_height)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(days => $9), $10, $11, $12)",
        id,
        new.by.repo.as_uuid(),
        new.by.run.as_uuid(),
        new.by.job,
        new.name,
        new.file,
        new.sha256,
        new.size,
        new.days,
        new.preview.map(|picture| &*picture.sha256),
        new.preview.map(|picture| picture.width),
        new.preview.map(|picture| picture.height)
    )
    .execute(exec)
    .await?;
    Ok(id)
}

pub async fn remove(exec: impl PgExecutor<'_>, id: Uuid) -> Result<bool, DbError> {
    let removed = sqlx::query!("DELETE FROM ci_artifacts WHERE id = $1", id);
    Ok(removed.execute(exec).await?.rows_affected() == 1)
}

/// Removes those that were to be kept only until now, of one repository or
/// of all.
pub async fn purge(exec: impl PgExecutor<'_>, repo: Option<RepoId>) -> Result<u64, DbError> {
    let purged = sqlx::query!(
        "DELETE FROM ci_artifacts WHERE expires_at <= now() AND ($1::uuid IS NULL OR repo_id = $1)",
        repo.map(|repo| *repo.as_uuid())
    );
    Ok(purged.execute(exec).await?.rows_affected())
}

/// Removes all, since a backup has none of the files.
pub async fn forget_all(exec: impl PgExecutor<'_>) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM ci_artifacts")
        .execute(exec)
        .await?;
    Ok(())
}

/// Which of these files no artifact and no preview has.
pub async fn unneeded(exec: impl PgExecutor<'_>, files: &[String]) -> Result<Vec<String>, DbError> {
    let unneeded = sqlx::query_scalar!(
        r#"SELECT f.hash AS "hash!" FROM unnest($1::text[]) AS f (hash)
         WHERE NOT EXISTS (SELECT 1 FROM ci_artifacts a WHERE a.sha256 = f.hash)
           AND NOT EXISTS (SELECT 1 FROM ci_artifacts a WHERE a.preview_sha256 = f.hash)"#,
        files
    );
    Ok(unneeded.fetch_all(exec).await?)
}
