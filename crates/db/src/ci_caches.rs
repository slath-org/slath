// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI jobs keep for jobs of later runs.

use slath_core::ids::{RepoId, RunnerId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// Where the entries of a job belong, and where else it may look.
#[derive(Debug, Clone)]
pub struct Place {
    pub repo: RepoId,
    pub is_external: bool,
    /// The full name of the run's ref.
    own: Vec<u8>,
    /// Those whose trusted entries it can read as well, the best first.
    others: Vec<Vec<u8>>,
}

impl Place {
    const fn trust(&self) -> &'static str {
        if self.is_external {
            "external"
        } else {
            "trusted"
        }
    }

    /// The trust and the ref of all entries that it can read.
    fn readable(&self) -> (Vec<String>, Vec<Vec<u8>>) {
        let own = (self.trust().to_owned(), self.own.clone());
        let others = self.others.iter();
        let others = others.map(|name| ("trusted".to_owned(), name.clone()));
        std::iter::once(own).chain(others).unzip()
    }
}

/// Nothing if the task isn't this runner's or has ended.
pub async fn place(
    exec: impl PgExecutor<'_>,
    task: Uuid,
    runner: RunnerId,
) -> Result<Option<Place>, DbError> {
    let row = sqlx::query!(
        r#"SELECT j.repo_id, j.trust = 'external' AS "is_external!", r.ref AS own,
             m.target_branch AS "target?", p.default_branch
         FROM ci_jobs j
         JOIN workflow_runs r ON r.id = j.run_id
         JOIN repositories p ON p.id = j.repo_id
         LEFT JOIN merge_requests m ON m.id = r.mr_id
         WHERE j.task_id = $1 AND j.runner_id = $2 AND j.finished_at IS NULL"#,
        task,
        runner.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(row.map(|row| {
        let others = row.target.into_iter().chain([row.default_branch]);
        Place {
            repo: RepoId::from_uuid(row.repo_id),
            is_external: row.is_external,
            own: row.own,
            others: others
                .map(|name| format!("refs/heads/{name}").into_bytes())
                .collect(),
        }
    }))
}

#[derive(Debug, Clone)]
pub struct Cache {
    pub id: Uuid,
    pub key: String,
    pub sha256: String,
    pub size: i64,
}

/// The best entry for a job: the one with exactly the first of the names,
/// or else the newest that begins with one of them.
pub async fn find(
    exec: impl PgExecutor<'_>,
    place: &Place,
    names: &[String],
    version: &str,
) -> Result<Option<Cache>, DbError> {
    let (trusts, refs) = place.readable();
    let found = sqlx::query_as!(
        Cache,
        r#"SELECT c.id, c.key, c.sha256, c.size_bytes AS size
         FROM unnest($2::text[], $3::bytea[]) WITH ORDINALITY AS r (trust, ref, position)
         JOIN ci_caches c ON c.repo_id = $1 AND c.trust = r.trust AND c.ref = r.ref
             AND c.version = $5
         JOIN unnest($4::text[]) WITH ORDINALITY AS n (start, position)
             ON starts_with(c.key, n.start)
         ORDER BY c.key = ($4::text[])[1] DESC, r.position, n.position, c.created_at DESC
         LIMIT 1"#,
        place.repo.as_uuid(),
        &trusts,
        &refs,
        names,
        version
    );
    Ok(found.fetch_optional(exec).await?)
}

/// An entry that a job can read.
pub async fn get(
    exec: impl PgExecutor<'_>,
    place: &Place,
    id: Uuid,
) -> Result<Option<Cache>, DbError> {
    let (trusts, refs) = place.readable();
    let found = sqlx::query_as!(
        Cache,
        r#"SELECT id, key, sha256, size_bytes AS size FROM ci_caches
         WHERE id = $1 AND repo_id = $2
           AND (trust, ref) IN (SELECT * FROM unnest($3::text[], $4::bytea[]))"#,
        id,
        place.repo.as_uuid(),
        &trusts,
        &refs
    );
    Ok(found.fetch_optional(exec).await?)
}

/// Notes that an entry was used, once an hour at most.
pub async fn touch(exec: impl PgExecutor<'_>, id: Uuid) -> Result<(), DbError> {
    let hourly = sqlx::query!(
        "UPDATE ci_caches SET used_at = now()
         WHERE id = $1 AND used_at < now() - interval '1 hour'",
        id
    );
    hourly.execute(exec).await?;
    Ok(())
}

/// Whether there's an entry where the job would put this one.
pub async fn exists(
    exec: impl PgExecutor<'_>,
    place: &Place,
    key: &str,
    version: &str,
) -> Result<bool, DbError> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM ci_caches WHERE repo_id = $1 AND trust = $2
             AND ref = $3 AND version = $4 AND key = $5) AS "e!""#,
        place.repo.as_uuid(),
        place.trust(),
        place.own,
        version,
        key
    );
    Ok(exists.fetch_one(exec).await?)
}

/// Lets only one entry of a repository at a time count what's there.
pub async fn lock_repo(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci_caches:' || $1::text, 0))",
        repo.to_string()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// How many entries a repository has, and how many bytes.
pub async fn used(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<(i64, i64), DbError> {
    let row = sqlx::query!(
        r#"SELECT count(*) AS "count!", COALESCE(sum(size_bytes), 0)::bigint AS "bytes!"
         FROM ci_caches WHERE repo_id = $1"#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok((row.count, row.bytes))
}

/// Removes the entries of a repository that weren't used for the longest
/// time, until there are `count` and `bytes` less. External ones go first,
/// and an external job removes no others. Returns the names of files that
/// may not be needed anymore.
pub async fn make_room(
    exec: impl PgExecutor<'_>,
    place: &Place,
    (count, bytes): (i64, i64),
) -> Result<Vec<String>, DbError> {
    let gone = sqlx::query_scalar!(
        r#"WITH oldest AS (
             SELECT id, row_number() OVER w AS number,
                 (sum(size_bytes) OVER w)::bigint - size_bytes AS before
             FROM ci_caches WHERE repo_id = $1 AND (NOT $4 OR trust = 'external')
             WINDOW w AS (ORDER BY trust = 'trusted', used_at, id))
         DELETE FROM ci_caches c USING oldest
         WHERE c.id = oldest.id AND (oldest.number <= $2 OR oldest.before < $3)
         RETURNING c.sha256"#,
        place.repo.as_uuid(),
        count,
        bytes,
        place.is_external
    );
    Ok(gone.fetch_all(exec).await?)
}

/// Keeps an entry. The caller has checked that there's none like it.
pub async fn insert(
    exec: impl PgExecutor<'_>,
    place: &Place,
    (key, version): (&str, &str),
    (sha256, size): (&str, i64),
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO ci_caches (id, repo_id, trust, ref, key, version, sha256, size_bytes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        Uuid::now_v7(),
        place.repo.as_uuid(),
        place.trust(),
        place.own,
        key,
        version,
        sha256,
        size
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// An entry as people see it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: Uuid,
    pub key: String,
    /// The full name of the branch or tag that it belongs to.
    pub ref_name: Vec<u8>,
    pub is_external: bool,
    pub size: i64,
    pub created_at: OffsetDateTime,
    pub used_at: OffsetDateTime,
}

/// The entries of a repository, the last used first: so many from an
/// offset.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    (offset, count): (i64, i64),
) -> Result<Vec<Entry>, DbError> {
    let entries = sqlx::query_as!(
        Entry,
        r#"SELECT id, key, ref AS ref_name, trust = 'external' AS "is_external!",
             size_bytes AS size, created_at, used_at
         FROM ci_caches WHERE repo_id = $1 ORDER BY used_at DESC, id OFFSET $2 LIMIT $3"#,
        repo.as_uuid(),
        offset,
        count
    );
    Ok(entries.fetch_all(exec).await?)
}

/// Removes one entry of a repository, or all. Returns the names of files
/// that may not be needed anymore, one for each.
pub async fn remove(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    only: Option<Uuid>,
) -> Result<Vec<String>, DbError> {
    let removed = sqlx::query_scalar!(
        "DELETE FROM ci_caches WHERE repo_id = $1 AND ($2::uuid IS NULL OR id = $2)
         RETURNING sha256",
        repo.as_uuid(),
        only
    );
    Ok(removed.fetch_all(exec).await?)
}

/// Removes those that nobody has used for so many days.
pub async fn purge(exec: impl PgExecutor<'_>, days: i32) -> Result<u64, DbError> {
    let purged = sqlx::query!(
        "DELETE FROM ci_caches WHERE used_at < now() - make_interval(days => $1)",
        days
    );
    Ok(purged.execute(exec).await?.rows_affected())
}

/// Removes all, since a backup has none of the files.
pub async fn forget_all(exec: impl PgExecutor<'_>) -> Result<(), DbError> {
    sqlx::query!("DELETE FROM ci_caches").execute(exec).await?;
    Ok(())
}

/// Which of these files no entry has.
pub async fn unneeded(exec: impl PgExecutor<'_>, files: &[String]) -> Result<Vec<String>, DbError> {
    let unneeded = sqlx::query_scalar!(
        r#"SELECT f.hash AS "hash!" FROM unnest($1::text[]) AS f (hash)
         WHERE NOT EXISTS (SELECT 1 FROM ci_caches c WHERE c.sha256 = f.hash)"#,
        files
    );
    Ok(unneeded.fetch_all(exec).await?)
}
