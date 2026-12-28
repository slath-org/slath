// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The merge queue: who waits to land on a branch, and the commits that are
//! tested for it. An entry goes when it has landed or left; what was tested
//! stays as evidence.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// A merge request that waits for its turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub mr_id: Uuid,
    pub repo_id: Uuid,
    pub target_branch: String,
    /// Entries land in this order. The numbers have gaps.
    pub place: i64,
    /// It lands as this person.
    pub added_by: Uuid,
    pub added_at: OffsetDateTime,
    /// The commit that they saw: no other lands.
    pub head_oid: String,
    pub strategy: String,
    pub commit_message: Option<String>,
    pub delete_source: Option<bool>,
    /// The top change, if only a part of its stack is to land.
    pub upto_change: Option<String>,
    /// Why it can't be tested yet, and the commit that it couldn't be built
    /// on.
    pub waits_for: Option<String>,
    pub refused_on: Option<String>,
    /// The directories with a changed file, `""` for the root; `None` if
    /// they aren't known.
    pub folders: Option<Vec<String>>,
    /// With lanes, those that it's in and the entries that it waits for, as
    /// the service has left it.
    pub plan: Option<serde_json::Value>,
    /// After a batch has failed, those with the same number are tested
    /// together, and with no others.
    pub part: Option<i64>,
}

pub struct NewEntry<'a> {
    pub mr: MergeRequestId,
    pub repo: RepoId,
    pub target_branch: &'a str,
    pub added_by: UserId,
    pub head_oid: &'a str,
    pub strategy: &'a str,
    pub commit_message: Option<&'a str>,
    pub delete_source: Option<bool>,
    pub upto_change: Option<&'a str>,
    pub folders: Option<&'a [String]>,
}

/// Puts a merge request at the end of its target's queue. Returns whether
/// it wasn't in one.
pub async fn add(exec: impl PgExecutor<'_>, new: &NewEntry<'_>) -> Result<bool, DbError> {
    let added = sqlx::query!(
        "INSERT INTO merge_queue_entries (mr_id, repo_id, target_branch, added_by, head_oid,
             strategy, commit_message, delete_source, upto_change, folders)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (mr_id) DO NOTHING",
        new.mr.as_uuid(),
        new.repo.as_uuid(),
        new.target_branch,
        new.added_by.as_uuid(),
        new.head_oid,
        new.strategy,
        new.commit_message,
        new.delete_source,
        new.upto_change,
        new.folders
    )
    .execute(exec)
    .await?;
    Ok(added.rows_affected() > 0)
}

pub async fn get(exec: impl PgExecutor<'_>, mr: MergeRequestId) -> Result<Option<Entry>, DbError> {
    Ok(sqlx::query_as!(
        Entry,
        "SELECT * FROM merge_queue_entries WHERE mr_id = $1",
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?)
}

/// The queues that these merge requests wait in.
pub async fn queues_of(
    exec: impl PgExecutor<'_>,
    mrs: &[Uuid],
) -> Result<Vec<(RepoId, String)>, DbError> {
    let queues = sqlx::query!(
        "SELECT DISTINCT repo_id, target_branch FROM merge_queue_entries WHERE mr_id = ANY($1)",
        mrs
    )
    .fetch_all(exec)
    .await?;
    let queues = queues.into_iter();
    Ok(queues
        .map(|q| (RepoId::from_uuid(q.repo_id), q.target_branch))
        .collect())
}

/// The queue of a branch, first to last.
pub async fn entries(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<Vec<Entry>, DbError> {
    Ok(sqlx::query_as!(
        Entry,
        "SELECT * FROM merge_queue_entries WHERE repo_id = $1 AND target_branch = $2
         ORDER BY place",
        repo.as_uuid(),
        branch
    )
    .fetch_all(exec)
    .await?)
}

/// What people see of an entry's merge request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub mr_id: Uuid,
    pub number: i32,
    pub title: String,
    /// Who wrote the title.
    pub origin: Origin,
    /// `None` for deleted accounts.
    pub author: Option<String>,
    /// Who has added the entry.
    pub added_by: String,
}

/// The merge requests of entries, in any order.
pub async fn about(exec: impl PgExecutor<'_>, mrs: &[Uuid]) -> Result<Vec<About>, DbError> {
    let found = sqlx::query!(
        r#"SELECT m.id AS mr_id, m.number, m.title, m.origin, author.name::text AS author,
                  adder.name::text AS "added_by!"
           FROM merge_queue_entries e JOIN merge_requests m ON m.id = e.mr_id
           JOIN users b ON b.id = e.added_by JOIN namespaces adder ON adder.id = b.namespace_id
           LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces author ON author.id = u.namespace_id
           WHERE e.mr_id = ANY($1)"#,
        mrs
    )
    .fetch_all(exec)
    .await?;
    let about = found.into_iter().map(|r| About {
        mr_id: r.mr_id,
        number: r.number,
        title: r.title,
        origin: crate::origin(&r.origin),
        author: r.author,
        added_by: r.added_by,
    });
    Ok(about.collect())
}

/// The branches with a queue that isn't empty, and how long each is; of one
/// repository, or of all.
pub async fn queues(
    exec: impl PgExecutor<'_>,
    repo: Option<RepoId>,
) -> Result<Vec<(RepoId, String, i64)>, DbError> {
    let queues = sqlx::query!(
        r#"SELECT repo_id, target_branch, count(*) AS "entries!" FROM merge_queue_entries
           WHERE $1::uuid IS NULL OR repo_id = $1
           GROUP BY repo_id, target_branch ORDER BY target_branch, repo_id"#,
        repo.map(|repo| *repo.as_uuid())
    )
    .fetch_all(exec)
    .await?;
    let queues = queues.into_iter();
    Ok(queues
        .map(|q| (RepoId::from_uuid(q.repo_id), q.target_branch, q.entries))
        .collect())
}

/// Whether anybody waits to land on a branch.
pub async fn has_entries(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM merge_queue_entries
               WHERE repo_id = $1 AND target_branch = $2) AS "has_entries!""#,
        repo.as_uuid(),
        branch
    )
    .fetch_one(exec)
    .await?)
}

/// The entries of a branch whose merge requests aren't what was added
/// anymore: closed, for another branch, or with another head.
pub async fn changed(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<Vec<Uuid>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT e.mr_id FROM merge_queue_entries e JOIN merge_requests m ON m.id = e.mr_id
         WHERE e.repo_id = $1 AND e.target_branch = $2
           AND (m.state <> 'open' OR m.target_branch <> e.target_branch
                OR e.head_oid IS DISTINCT FROM (SELECT v.head_oid FROM mr_revisions v
                       WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1))",
        repo.as_uuid(),
        branch
    )
    .fetch_all(exec)
    .await?)
}

/// Takes a merge request out of its queue. Only one caller gets the entry.
pub async fn take(exec: impl PgExecutor<'_>, mr: MergeRequestId) -> Result<Option<Entry>, DbError> {
    Ok(sqlx::query_as!(
        Entry,
        "DELETE FROM merge_queue_entries WHERE mr_id = $1 RETURNING *",
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?)
}

/// Notes why an entry can't be built on a commit, or that it was built.
pub async fn set_refused(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    refused: Option<(&str, &str)>,
) -> Result<(), DbError> {
    let (why, on) = refused.unzip();
    sqlx::query!(
        "UPDATE merge_queue_entries SET waits_for = $2, refused_on = $3 WHERE mr_id = $1",
        mr.as_uuid(),
        why,
        on
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Keeps what the lanes make of an entry, for those who look at the queue.
pub async fn set_plan(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    plan: Option<&serde_json::Value>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_queue_entries SET plan = $2 WHERE mr_id = $1",
        mr.as_uuid(),
        plan
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Has these entries tested together from now on, and with no others.
pub async fn set_part(exec: impl PgExecutor<'_>, mrs: &[Uuid], part: i64) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_queue_entries SET part = $2 WHERE mr_id = ANY($1)",
        mrs,
        part
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// The merge requests in the queue of a branch: place and number.
pub async fn places(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<Vec<(i64, i32)>, DbError> {
    let places = sqlx::query!(
        "SELECT e.place, m.number FROM merge_queue_entries e
         JOIN merge_requests m ON m.id = e.mr_id
         WHERE e.repo_id = $1 AND e.target_branch = $2 ORDER BY e.place",
        repo.as_uuid(),
        branch
    )
    .fetch_all(exec)
    .await?;
    Ok(places.into_iter().map(|r| (r.place, r.number)).collect())
}

/// The numbers of merge requests, in the order of the numbers.
pub async fn numbers(exec: impl PgExecutor<'_>, mrs: &[Uuid]) -> Result<Vec<i32>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT number FROM merge_requests WHERE id = ANY($1) ORDER BY number",
        mrs
    )
    .fetch_all(exec)
    .await?)
}

/// A commit that is tested, since the branch would point to it next.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: Uuid,
    /// Whose changes it adds to its base, first to last.
    pub mr_ids: Vec<Uuid>,
    /// The commit of each that they were taken from.
    pub head_oids: Vec<String>,
    /// The [`Entry::place`]s of the entries that it was built for.
    pub places: Vec<i64>,
    /// The branch's head, or the candidate ahead.
    pub base_oid: String,
    pub commit_oid: String,
    /// The branch's head that it was built for.
    pub target_oid: Option<String>,
    /// The candidates whose changes it holds besides its own.
    pub ahead: Vec<Uuid>,
    /// What else landing needs, as the one who built it has left it.
    pub built: serde_json::Value,
    pub created_at: OffsetDateTime,
}

pub struct NewCandidate<'a> {
    pub repo: RepoId,
    pub target_branch: &'a str,
    pub mr_ids: &'a [Uuid],
    pub head_oids: &'a [String],
    pub places: &'a [i64],
    pub base_oid: &'a str,
    pub commit_oid: &'a str,
    pub target_oid: &'a str,
    pub ahead: &'a [Uuid],
    pub built: &'a serde_json::Value,
}

/// Stores a candidate, unless there's one for the same already.
pub async fn insert_candidate(
    exec: impl PgExecutor<'_>,
    new: &NewCandidate<'_>,
) -> Result<Option<Uuid>, DbError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO merge_queue_candidates (id, repo_id, target_branch, mr_ids, head_oids,
             places, base_oid, commit_oid, target_oid, ahead, built)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT DO NOTHING RETURNING id",
        Uuid::now_v7(),
        new.repo.as_uuid(),
        new.target_branch,
        new.mr_ids,
        new.head_oids,
        new.places,
        new.base_oid,
        new.commit_oid,
        new.target_oid,
        new.ahead,
        new.built
    )
    .fetch_optional(exec)
    .await?)
}

/// The candidates of a branch that are still tested.
pub async fn candidates(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<Vec<Candidate>, DbError> {
    Ok(sqlx::query_as!(
        Candidate,
        "SELECT id, mr_ids, head_oids, places, base_oid, commit_oid, target_oid, ahead, built,
             created_at
         FROM merge_queue_candidates
         WHERE repo_id = $1 AND target_branch = $2 AND ended_at IS NULL ORDER BY id",
        repo.as_uuid(),
        branch
    )
    .fetch_all(exec)
    .await?)
}

/// One of them, with its repository and branch.
pub async fn candidate(
    exec: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<(RepoId, String, Candidate)>, DbError> {
    let found = sqlx::query!(
        "SELECT id, repo_id, target_branch, mr_ids, head_oids, places, base_oid, commit_oid,
             target_oid, ahead, built, created_at
         FROM merge_queue_candidates WHERE id = $1 AND ended_at IS NULL",
        id
    )
    .fetch_optional(exec)
    .await?;
    Ok(found.map(|c| {
        let candidate = Candidate {
            id: c.id,
            mr_ids: c.mr_ids,
            head_oids: c.head_oids,
            places: c.places,
            base_oid: c.base_oid,
            commit_oid: c.commit_oid,
            target_oid: c.target_oid,
            ahead: c.ahead,
            built: c.built,
            created_at: c.created_at,
        };
        (RepoId::from_uuid(c.repo_id), c.target_branch, candidate)
    }))
}

/// One that has landed, as the branch's log has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub id: Uuid,
    pub mr_ids: Vec<Uuid>,
    /// The commit that landed, and the branch's head right before.
    pub landed_oid: String,
    pub onto_oid: String,
}

/// The newest landings on a branch, the last one first.
pub async fn landings(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
    most: i64,
) -> Result<Vec<Landing>, DbError> {
    Ok(sqlx::query_as!(
        Landing,
        r#"SELECT id, mr_ids, landed_oid AS "landed_oid!", onto_oid AS "onto_oid!"
           FROM merge_queue_candidates
           WHERE repo_id = $1 AND target_branch = $2 AND landed_oid IS NOT NULL
           ORDER BY ended_at DESC, id DESC LIMIT $3"#,
        repo.as_uuid(),
        branch,
        most
    )
    .fetch_all(exec)
    .await?)
}

/// Ends a candidate that has landed as the commit `landed`.
pub async fn land(
    exec: impl PgExecutor<'_>,
    id: Uuid,
    (onto, landed): (&str, &str),
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_queue_candidates
         SET outcome = 'landed', ended_at = clock_timestamp(), onto_oid = $2, landed_oid = $3
         WHERE id = $1 AND ended_at IS NULL",
        id,
        onto,
        landed
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Ends candidates that won't land: `failed` or `dropped`. Returns those that
/// nobody had ended yet.
pub async fn end_candidates(
    exec: impl PgExecutor<'_>,
    ids: &[Uuid],
    outcome: &str,
    reason: Option<&str>,
) -> Result<Vec<Uuid>, DbError> {
    Ok(sqlx::query_scalar!(
        "UPDATE merge_queue_candidates SET outcome = $2, reason = $3, ended_at = now()
         WHERE id = ANY($1) AND ended_at IS NULL RETURNING id",
        ids,
        outcome,
        reason
    )
    .fetch_all(exec)
    .await?)
}

/// The branches for which a commit is tested: a new status on it may let
/// them go on.
pub async fn tested_for(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    commit: &str,
) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT DISTINCT target_branch FROM merge_queue_candidates
         WHERE repo_id = $1 AND commit_oid = $2 AND ended_at IS NULL",
        repo.as_uuid(),
        commit
    )
    .fetch_all(exec)
    .await?)
}
