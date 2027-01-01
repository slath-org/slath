// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge requests and their revisions.

use slath_core::ids::{MergeRequestId, RepoId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;

use crate::DbError;

/// A revision's pinned head, as the reconciler checks it.
#[derive(Debug, Clone)]
pub struct RevisionHead {
    pub mr_id: MergeRequestId,
    pub seq: i32,
    pub head_oid: String,
    pub missing_objects: bool,
}

/// Every revision head of the merge requests targeting `repo`, oldest first.
pub async fn revision_heads(
    db: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<RevisionHead>, DbError> {
    let rows = sqlx::query!(
        "SELECT v.mr_id, v.seq, v.head_oid, v.missing_objects
           FROM mr_revisions v JOIN merge_requests m ON m.id = v.mr_id
          WHERE m.repo_id = $1
          ORDER BY v.mr_id, v.seq",
        repo.as_uuid()
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| RevisionHead {
            mr_id: MergeRequestId::from_uuid(r.mr_id),
            seq: r.seq,
            head_oid: r.head_oid,
            missing_objects: r.missing_objects,
        })
        .collect())
}

/// Records whether a revision's pinned head is missing from Git.
pub async fn set_revision_missing(
    db: impl PgExecutor<'_>,
    mr: MergeRequestId,
    seq: i32,
    missing: bool,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE mr_revisions SET missing_objects = $3 WHERE mr_id = $1 AND seq = $2",
        mr.as_uuid(),
        seq,
        missing
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A merge request as pages and the API show it.
#[derive(Debug, Clone)]
pub struct MergeRequest {
    pub id: MergeRequestId,
    pub repo_id: RepoId,
    pub number: i32,
    pub author_id: Option<slath_core::ids::UserId>,
    /// `None` for deleted accounts.
    pub author: Option<String>,
    pub title: String,
    pub description: String,
    pub draft: bool,
    /// `triage`, `iterating`, `waiting_for_checks`, or `ready` (the
    /// attention gate).
    pub attention: String,
    /// Who wrote the title and description (origin labels).
    pub origin: Origin,
    pub target_branch: String,
    pub source_repo_id: Option<RepoId>,
    /// Full ref name in the source repository.
    pub source_ref: Vec<u8>,
    pub allow_maintainer_edits: bool,
    /// `open`, `merged`, or `closed`.
    pub state: String,
    pub milestone_id: Option<uuid::Uuid>,
    pub delete_source_on_merge: bool,
    pub merged_at: Option<time::OffsetDateTime>,
    /// Where the target was after it landed.
    pub merged_oid: Option<String>,
    pub closed_at: Option<time::OffsetDateTime>,
    pub created_at: time::OffsetDateTime,
    pub updated_at: time::OffsetDateTime,
    pub comments: i64,
    /// Head of the current (highest) revision, if any.
    pub head_oid: Option<String>,
    pub revisions: i32,
    /// Fork MRs: what push protection found in a source head that wasn't
    /// fetched (see `service::push_protection::BlockedSource`).
    pub source_findings: Option<serde_json::Value>,
    /// The person who took responsibility or accepted a handover; `None`
    /// leaves the default (see `service::accountable`).
    pub accountable_id: Option<slath_core::ids::UserId>,
    /// `taken` or `accepted`, how `accountable_id` got there.
    pub accountable_how: Option<String>,
    /// The person a pending handover waits for.
    pub accountable_offer_id: Option<slath_core::ids::UserId>,
    /// Why a member closed it, if they said so.
    pub close_reason: Option<String>,
}

impl MergeRequest {
    /// Whether nobody is asked to review it for now: a draft, one from
    /// outside that no member has accepted, or a bot's that isn't ready yet.
    #[must_use]
    pub fn held(&self) -> bool {
        self.draft || self.attention != "ready"
    }

    /// The source branch's short name (lossy for non-UTF-8 names).
    #[must_use]
    pub fn source_branch(&self) -> String {
        let r = String::from_utf8_lossy(&self.source_ref);
        r.strip_prefix("refs/heads/").unwrap_or(&r).to_owned()
    }
}

macro_rules! to_mr {
    ($r:expr) => {
        MergeRequest {
            id: MergeRequestId::from_uuid($r.id),
            repo_id: RepoId::from_uuid($r.repo_id),
            number: $r.number,
            author_id: $r.author_id.map(slath_core::ids::UserId::from_uuid),
            author: $r.author,
            title: $r.title,
            description: $r.description,
            draft: $r.draft,
            attention: $r.attention,
            origin: crate::origin(&$r.origin),
            target_branch: $r.target_branch,
            source_repo_id: $r.source_repo_id.map(RepoId::from_uuid),
            source_ref: $r.source_ref,
            allow_maintainer_edits: $r.allow_maintainer_edits,
            state: $r.state,
            milestone_id: $r.milestone_id,
            delete_source_on_merge: $r.delete_source_on_merge,
            merged_at: $r.merged_at,
            merged_oid: $r.merged_oid,
            closed_at: $r.closed_at,
            created_at: $r.created_at,
            updated_at: $r.updated_at,
            comments: $r.comments,
            head_oid: $r.head_oid,
            revisions: $r.revisions,
            source_findings: $r.source_findings,
            accountable_id: $r.accountable_id.map(slath_core::ids::UserId::from_uuid),
            accountable_how: $r.accountable_how,
            accountable_offer_id: $r
                .accountable_offer_id
                .map(slath_core::ids::UserId::from_uuid),
            close_reason: $r.close_reason,
        }
    };
}
pub(crate) use to_mr;

/// What a new merge request needs.
#[derive(Debug)]
pub struct NewMergeRequest<'a> {
    pub repo: RepoId,
    pub number: i32,
    pub author: slath_core::ids::UserId,
    pub title: &'a str,
    pub description: &'a str,
    pub draft: bool,
    /// `triage` for one that a member looks at first, `iterating` for a
    /// bot's, else `ready`.
    pub attention: &'a str,
    /// The author's origin, for the title and description.
    pub origin: Origin,
    pub target_branch: &'a str,
    pub source_repo: RepoId,
    pub source_ref: &'a [u8],
    pub allow_maintainer_edits: bool,
    pub delete_source_on_merge: bool,
    pub milestone: Option<uuid::Uuid>,
}

/// Inserts a merge request. A second open one for the same source and
/// target is a [`DbError::Conflict`] on `source`.
pub async fn insert(
    tx: &mut sqlx::PgConnection,
    m: &NewMergeRequest<'_>,
) -> Result<MergeRequestId, DbError> {
    let id = MergeRequestId::new();
    let r = sqlx::query!(
        "INSERT INTO merge_requests (id, repo_id, number, author_id, title, description, draft,
             target_branch, source_repo_id, source_ref, allow_maintainer_edits,
             delete_source_on_merge, milestone_id, attention, origin)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        id.as_uuid(),
        m.repo.as_uuid(),
        m.number,
        m.author.as_uuid(),
        m.title,
        m.description,
        m.draft,
        m.target_branch,
        m.source_repo.as_uuid(),
        m.source_ref,
        m.allow_maintainer_edits,
        m.delete_source_on_merge,
        m.milestone,
        m.attention,
        m.origin.as_str()
    )
    .execute(&mut *tx)
    .await;
    match r {
        Ok(_) => Ok(id),
        Err(sqlx::Error::Database(e)) if e.constraint() == Some("merge_requests_open_pair") => {
            Err(DbError::Conflict("source"))
        }
        Err(e) => Err(e.into()),
    }
}

/// One merge request by number.
pub async fn get(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    number: i32,
) -> Result<Option<MergeRequest>, DbError> {
    let r = sqlx::query!(
        r#"SELECT m.id, m.repo_id, m.number, m.author_id, n.name::text AS author, m.title, m.description,
                  m.draft, m.attention, m.origin, m.target_branch, m.source_repo_id, m.source_ref, m.allow_maintainer_edits,
                  m.state, m.milestone_id, m.delete_source_on_merge, m.merged_at, m.merged_oid, m.closed_at, m.source_findings,
                  m.accountable_id, m.accountable_how, m.accountable_offer_id, m.close_reason,
                  m.created_at, m.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'merge_request' AND c.subject_id = m.id
                     AND c.deleted_at IS NULL) AS "comments!",
                  (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS head_oid,
                  (SELECT count(*)::int FROM mr_revisions v WHERE v.mr_id = m.id) AS "revisions!"
           FROM merge_requests m LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE m.repo_id = $1 AND m.number = $2 AND NOT m.hidden"#,
        repo.as_uuid(),
        number
    )
    .fetch_optional(exec)
    .await?;
    Ok(r.map(|r| to_mr!(r)))
}

pub async fn get_by_id(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
) -> Result<Option<MergeRequest>, DbError> {
    let r = sqlx::query!(
        r#"SELECT m.id, m.repo_id, m.number, m.author_id, n.name::text AS author, m.title, m.description,
                  m.draft, m.attention, m.origin, m.target_branch, m.source_repo_id, m.source_ref, m.allow_maintainer_edits,
                  m.state, m.milestone_id, m.delete_source_on_merge, m.merged_at, m.merged_oid, m.closed_at, m.source_findings,
                  m.accountable_id, m.accountable_how, m.accountable_offer_id, m.close_reason,
                  m.created_at, m.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'merge_request' AND c.subject_id = m.id
                     AND c.deleted_at IS NULL) AS "comments!",
                  (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS head_oid,
                  (SELECT count(*)::int FROM mr_revisions v WHERE v.mr_id = m.id) AS "revisions!"
           FROM merge_requests m LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE m.id = $1"#,
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(r.map(|r| to_mr!(r)))
}

/// What only merge request lists filter or order by, beyond the filter
/// they share with issues. Every condition holds together with the others.
#[derive(Debug, Clone, Default)]
pub struct ListOptions {
    /// Order by the readiness snapshot first: current ones by tone
    /// (`done`, `blocking`, `waiting`) and headline, outdated ones last.
    pub grouped: bool,
    /// Open, ready for review, by someone else, and this user or a team
    /// of theirs is asked to review it (as [`crate::your_work::mrs`] for reviewers).
    pub reviewer: Option<slath_core::ids::UserId>,
    /// Written by this user.
    pub mine: Option<slath_core::ids::UserId>,
    /// Open and not updated since.
    pub stalled_before: Option<time::OffsetDateTime>,
    /// Open with a current snapshot of tone `done` and this headline.
    pub ready: Option<&'static str>,
    /// With (`true`) or without (`false`) observed AI involvement; merge
    /// requests where it isn't known match neither.
    pub observed: Option<bool>,
    /// With or without claimed AI involvement, likewise.
    pub claimed: Option<bool>,
    /// Whether bound context records count as observed: the viewer sees
    /// all of the repository's records.
    pub with_context: bool,
    /// The current revision changes a file below this folder (a project's
    /// root, lowercase).
    pub touches: Option<String>,
    /// Something of it landed with less than the full review, and nobody has
    /// reviewed it since ([`crate::mr_landings`]).
    pub to_review: bool,
    /// Only those that wait for a member's look. The others leave them out,
    /// except for their author.
    pub triage: bool,
    /// Who looks at the list.
    pub viewer: Option<slath_core::ids::UserId>,
}

/// Merge requests of a repository matching an issue-style filter (state
/// `open`, `merged`, `closed`, or all) and the list options.
pub async fn list(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    f: &crate::issues::Filter,
    o: &ListOptions,
    offset: i64,
    limit: i64,
) -> Result<Vec<MergeRequest>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.repo_id, m.number, m.author_id, n.name::text AS author, m.title, m.description,
                  m.draft, m.attention, m.origin, m.target_branch, m.source_repo_id, m.source_ref, m.allow_maintainer_edits,
                  m.state, m.milestone_id, m.delete_source_on_merge, m.merged_at, m.merged_oid, m.closed_at, m.source_findings,
                  m.accountable_id, m.accountable_how, m.accountable_offer_id, m.close_reason,
                  m.created_at, m.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'merge_request' AND c.subject_id = m.id
                     AND c.deleted_at IS NULL) AS "comments!",
                  (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS head_oid,
                  (SELECT count(*)::int FROM mr_revisions v WHERE v.mr_id = m.id) AS "revisions!"
           FROM merge_requests m LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
             AND r.built_generation = r.generation AND r.built_format = $11
           WHERE m.repo_id = $1 AND NOT m.hidden
             AND ($2::uuid IS NULL OR m.author_id = $2)
             AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = $3))
             AND (SELECT count(*) FROM mr_labels l WHERE l.mr_id = m.id AND l.label_id = ANY($4)) = cardinality($4)
             AND ($5::uuid IS NULL OR m.milestone_id = $5)
             AND ($6::uuid IS NULL OR (m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
                  AND m.author_id IS DISTINCT FROM $6
                  AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                      AND (rv.user_id = $6 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $6)))))
             AND ($7::uuid IS NULL OR m.author_id = $7)
             AND ($8::timestamptz IS NULL OR (m.state = 'open' AND m.updated_at < $8))
             AND (NOT $9 OR (m.state = 'open' AND EXISTS (SELECT 1 FROM mr_readiness rr WHERE rr.mr_id = m.id
                  AND rr.built_generation = rr.generation AND rr.built_format = $11
                  AND rr.tone = 'done' AND rr.headline = $10)))
             AND ($12::text IS NULL OR m.state = $12)
             AND ($17::bool IS NULL OR slath_mr_ai_observed(m.id, $19) = $17)
             AND ($18::bool IS NULL OR slath_mr_ai_claimed(m.id) = $18)
             AND ($20::text IS NULL OR slath_mr_touches(m.id, $20))
             AND (NOT $21 OR EXISTS (SELECT 1 FROM mr_landings ml WHERE ml.mr_id = m.id AND ml.reviewed_at IS NULL
                  AND cardinality(ml.reasons) > 0 AND ml.outcome IS DISTINCT FROM 'reverted'))
             AND CASE WHEN $22 THEN m.attention = 'triage' ELSE m.attention <> 'triage' OR m.author_id = $23 END
           ORDER BY CASE WHEN NOT $16 THEN 0 WHEN r.tone = 'done' THEN 1 WHEN r.tone = 'blocking' THEN 2
                         WHEN r.tone = 'waiting' THEN 3 ELSE 4 END,
                    CASE WHEN $16 THEN r.headline END,
                    CASE WHEN $13 THEN m.updated_at ELSE m.created_at END DESC, m.number DESC
           OFFSET $14 LIMIT $15"#,
        repo.as_uuid(),
        f.author.map(|u| *u.as_uuid()),
        f.assignee.map(|u| *u.as_uuid()),
        &f.labels,
        f.milestone,
        o.reviewer.map(|u| *u.as_uuid()),
        o.mine.map(|u| *u.as_uuid()),
        o.stalled_before,
        o.ready.is_some(),
        o.ready.unwrap_or_default(),
        crate::mr_readiness::FORMAT,
        f.state,
        f.sort_updated,
        offset,
        limit,
        o.grouped,
        o.observed,
        o.claimed,
        o.with_context,
        o.touches.as_deref(),
        o.to_review,
        o.triage,
        o.viewer.map(|u| *u.as_uuid())
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| to_mr!(r)).collect())
}

/// Open merge requests matching a filter and the list options (but not
/// `ready`, which needs them) whose readiness snapshot is missing or
/// outdated, newest first, at most `limit`.
pub async fn outdated_readiness(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    f: &crate::issues::Filter,
    o: &ListOptions,
    limit: i64,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        r#"SELECT m.id FROM merge_requests m
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
           WHERE m.repo_id = $1
             AND ($2::uuid IS NULL OR m.author_id = $2)
             AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = $3))
             AND (SELECT count(*) FROM mr_labels l WHERE l.mr_id = m.id AND l.label_id = ANY($4)) = cardinality($4)
             AND ($5::uuid IS NULL OR m.milestone_id = $5)
             AND ($6::uuid IS NULL OR (m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
                  AND m.author_id IS DISTINCT FROM $6
                  AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                      AND (rv.user_id = $6 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $6)))))
             AND ($7::uuid IS NULL OR m.author_id = $7)
             AND ($8::timestamptz IS NULL OR (m.state = 'open' AND m.updated_at < $8))
             AND (NOT $9 OR (m.state = 'open' AND EXISTS (SELECT 1 FROM mr_readiness rr WHERE rr.mr_id = m.id
                  AND rr.built_generation = rr.generation AND rr.built_format = $11
                  AND rr.tone = 'done' AND rr.headline = $10)))
             AND m.state = 'open'
             AND (r.mr_id IS NULL OR r.built_generation IS DISTINCT FROM r.generation OR r.built_format <> $11)
             AND ($13::bool IS NULL OR slath_mr_ai_observed(m.id, $15) = $13)
             AND ($14::bool IS NULL OR slath_mr_ai_claimed(m.id) = $14)
             AND ($16::text IS NULL OR slath_mr_touches(m.id, $16))
             AND (NOT $17 OR EXISTS (SELECT 1 FROM mr_landings ml WHERE ml.mr_id = m.id AND ml.reviewed_at IS NULL
                  AND cardinality(ml.reasons) > 0 AND ml.outcome IS DISTINCT FROM 'reverted'))
             AND CASE WHEN $18 THEN m.attention = 'triage' ELSE m.attention <> 'triage' OR m.author_id = $19 END
           ORDER BY m.number DESC
           LIMIT $12"#,
        repo.as_uuid(),
        f.author.map(|u| *u.as_uuid()),
        f.assignee.map(|u| *u.as_uuid()),
        &f.labels,
        f.milestone,
        o.reviewer.map(|u| *u.as_uuid()),
        o.mine.map(|u| *u.as_uuid()),
        o.stalled_before,
        false,
        o.ready.unwrap_or_default(),
        crate::mr_readiness::FORMAT,
        limit,
        o.observed,
        o.claimed,
        o.with_context,
        o.touches.as_deref(),
        o.to_review,
        o.triage,
        o.viewer.map(|u| *u.as_uuid())
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// A readiness `(tone, headline)`, `None` when not computed yet, and how
/// many merge requests have it.
pub type GroupCount = (Option<(String, String)>, i64);

/// How many open merge requests matching a filter and the list options
/// have each current readiness `(tone, headline)`; `None` counts those
/// without a current snapshot.
pub async fn readiness_groups(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    f: &crate::issues::Filter,
    o: &ListOptions,
) -> Result<Vec<GroupCount>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.tone, r.headline, count(*) AS "count!"
           FROM merge_requests m
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
             AND r.built_generation = r.generation AND r.built_format = $11
           WHERE m.repo_id = $1
             AND ($2::uuid IS NULL OR m.author_id = $2)
             AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = $3))
             AND (SELECT count(*) FROM mr_labels l WHERE l.mr_id = m.id AND l.label_id = ANY($4)) = cardinality($4)
             AND ($5::uuid IS NULL OR m.milestone_id = $5)
             AND ($6::uuid IS NULL OR (m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
                  AND m.author_id IS DISTINCT FROM $6
                  AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                      AND (rv.user_id = $6 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $6)))))
             AND ($7::uuid IS NULL OR m.author_id = $7)
             AND ($8::timestamptz IS NULL OR (m.state = 'open' AND m.updated_at < $8))
             AND (NOT $9 OR (m.state = 'open' AND EXISTS (SELECT 1 FROM mr_readiness rr WHERE rr.mr_id = m.id
                  AND rr.built_generation = rr.generation AND rr.built_format = $11
                  AND rr.tone = 'done' AND rr.headline = $10)))
             AND m.state = 'open'
             AND ($12::bool IS NULL OR slath_mr_ai_observed(m.id, $14) = $12)
             AND ($13::bool IS NULL OR slath_mr_ai_claimed(m.id) = $13)
             AND ($15::text IS NULL OR slath_mr_touches(m.id, $15))
             AND (NOT $16 OR EXISTS (SELECT 1 FROM mr_landings ml WHERE ml.mr_id = m.id AND ml.reviewed_at IS NULL
                  AND cardinality(ml.reasons) > 0 AND ml.outcome IS DISTINCT FROM 'reverted'))
             AND CASE WHEN $17 THEN m.attention = 'triage' ELSE m.attention <> 'triage' OR m.author_id = $18 END
           GROUP BY r.tone, r.headline"#,
        repo.as_uuid(),
        f.author.map(|u| *u.as_uuid()),
        f.assignee.map(|u| *u.as_uuid()),
        &f.labels,
        f.milestone,
        o.reviewer.map(|u| *u.as_uuid()),
        o.mine.map(|u| *u.as_uuid()),
        o.stalled_before,
        o.ready.is_some(),
        o.ready.unwrap_or_default(),
        crate::mr_readiness::FORMAT,
        o.observed,
        o.claimed,
        o.with_context,
        o.touches.as_deref(),
        o.to_review,
        o.triage,
        o.viewer.map(|u| *u.as_uuid())
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.tone.zip(r.headline), r.count))
        .collect())
}

/// `(open, merged, closed)` counts matching a filter (its state ignored)
/// and the list options.
pub async fn counts(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    f: &crate::issues::Filter,
    o: &ListOptions,
) -> Result<(i64, i64, i64), DbError> {
    let r = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE m.state = 'open') AS "open!",
                  count(*) FILTER (WHERE m.state = 'merged') AS "merged!",
                  count(*) FILTER (WHERE m.state = 'closed') AS "closed!"
           FROM merge_requests m
           WHERE m.repo_id = $1 AND NOT m.hidden
             AND ($2::uuid IS NULL OR m.author_id = $2)
             AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = $3))
             AND (SELECT count(*) FROM mr_labels l WHERE l.mr_id = m.id AND l.label_id = ANY($4)) = cardinality($4)
             AND ($5::uuid IS NULL OR m.milestone_id = $5)
             AND ($6::uuid IS NULL OR (m.state = 'open' AND NOT m.draft AND m.attention = 'ready'
                  AND m.author_id IS DISTINCT FROM $6
                  AND EXISTS (SELECT 1 FROM mr_reviewers rv WHERE rv.mr_id = m.id AND rv.state = 'requested'
                      AND (rv.user_id = $6 OR rv.team_id IN (SELECT team_id FROM team_members WHERE user_id = $6)))))
             AND ($7::uuid IS NULL OR m.author_id = $7)
             AND ($8::timestamptz IS NULL OR (m.state = 'open' AND m.updated_at < $8))
             AND (NOT $9 OR (m.state = 'open' AND EXISTS (SELECT 1 FROM mr_readiness rr WHERE rr.mr_id = m.id
                  AND rr.built_generation = rr.generation AND rr.built_format = $11
                  AND rr.tone = 'done' AND rr.headline = $10)))
             AND ($12::bool IS NULL OR slath_mr_ai_observed(m.id, $14) = $12)
             AND ($13::bool IS NULL OR slath_mr_ai_claimed(m.id) = $13)
             AND ($15::text IS NULL OR slath_mr_touches(m.id, $15))
             AND (NOT $16 OR EXISTS (SELECT 1 FROM mr_landings ml WHERE ml.mr_id = m.id AND ml.reviewed_at IS NULL
                  AND cardinality(ml.reasons) > 0 AND ml.outcome IS DISTINCT FROM 'reverted'))
             AND CASE WHEN $17 THEN m.attention = 'triage' ELSE m.attention <> 'triage' OR m.author_id = $18 END"#,
        repo.as_uuid(),
        f.author.map(|u| *u.as_uuid()),
        f.assignee.map(|u| *u.as_uuid()),
        &f.labels,
        f.milestone,
        o.reviewer.map(|u| *u.as_uuid()),
        o.mine.map(|u| *u.as_uuid()),
        o.stalled_before,
        o.ready.is_some(),
        o.ready.unwrap_or_default(),
        crate::mr_readiness::FORMAT,
        o.observed,
        o.claimed,
        o.with_context,
        o.touches.as_deref(),
        o.to_review,
        o.triage,
        o.viewer.map(|u| *u.as_uuid())
    )
    .fetch_one(exec)
    .await?;
    Ok((r.open, r.merged, r.closed))
}

/// Open merge requests whose source is `(repo, ref)`.
pub async fn open_by_source(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    source_ref: &[u8],
) -> Result<Vec<(MergeRequestId, RepoId, i32)>, DbError> {
    let rows = sqlx::query!(
        "SELECT id, repo_id, number FROM merge_requests
          WHERE source_repo_id = $1 AND source_ref = $2 AND state = 'open' ORDER BY number",
        repo.as_uuid(),
        source_ref
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                MergeRequestId::from_uuid(r.id),
                RepoId::from_uuid(r.repo_id),
                r.number,
            )
        })
        .collect())
}

pub async fn update_text(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    title: &str,
    description: &str,
    origin: Origin,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_requests SET title = $2, description = $3, updated_at = now(),
             origin = CASE WHEN title IS DISTINCT FROM $2 OR description IS DISTINCT FROM $3
                 THEN slath_origin_least(origin, $4) ELSE origin END
         WHERE id = $1",
        id.as_uuid(),
        title,
        description,
        origin.as_str()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Sets draft; returns false if it already had that value.
pub async fn set_draft(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    draft: bool,
) -> Result<bool, DbError> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET draft = $2, updated_at = now() WHERE id = $1 AND draft <> $2",
        id.as_uuid(),
        draft
    )
    .execute(exec)
    .await?
    .rows_affected()
        == 1)
}

/// Moves the attention state from one of `from` to `to`; returns false if
/// it wasn't in any of them (so concurrent moves happen once).
pub async fn set_attention(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    from: &[&str],
    to: &str,
) -> Result<bool, DbError> {
    let from: Vec<String> = from.iter().map(|s| (*s).to_owned()).collect();
    Ok(sqlx::query!(
        "UPDATE merge_requests SET attention = $3, updated_at = now()
         WHERE id = $1 AND attention = ANY($2) AND state = 'open'",
        id.as_uuid(),
        &from,
        to
    )
    .execute(exec)
    .await?
    .rows_affected()
        == 1)
}

/// Open merge requests of a repository waiting for their required checks
/// before they reach their reviewers.
pub async fn waiting_for_checks(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<MergeRequestId>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM merge_requests
         WHERE repo_id = $1 AND attention = 'waiting_for_checks' AND state = 'open'",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(MergeRequestId::from_uuid)
    .collect())
}

/// Closes or reopens an open/closed merge request; false if unchanged.
/// A second open merge request for the same pair makes reopening a
/// [`DbError::Conflict`].
pub async fn set_open(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    open: bool,
    reason: Option<&str>,
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "UPDATE merge_requests SET state = CASE WHEN $2 THEN 'open' ELSE 'closed' END,
             closed_at = CASE WHEN $2 THEN NULL ELSE now() END,
             close_reason = CASE WHEN $2 THEN NULL ELSE $3 END, updated_at = now()
         WHERE id = $1 AND state = CASE WHEN $2 THEN 'closed' ELSE 'open' END",
        id.as_uuid(),
        open,
        reason
    )
    .execute(exec)
    .await;
    match r {
        Ok(r) => Ok(r.rows_affected() == 1),
        Err(sqlx::Error::Database(e)) if e.constraint() == Some("merge_requests_open_pair") => {
            Err(DbError::Conflict("source"))
        }
        Err(e) => Err(e.into()),
    }
}

pub async fn touch(exec: impl PgExecutor<'_>, id: MergeRequestId) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_requests SET updated_at = now() WHERE id = $1",
        id.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// A revision of a merge request.
#[derive(Debug, Clone)]
pub struct Revision {
    pub id: uuid::Uuid,
    pub seq: i32,
    pub base_oid: String,
    pub merge_base_oid: Option<String>,
    pub head_oid: String,
    pub pushed_by: Option<String>,
    pub commit_count: i32,
    pub mode: String,
    pub mode_reason: Option<String>,
    pub created_at: time::OffsetDateTime,
}

/// What a new revision records.
#[derive(Debug)]
pub struct NewRevision<'a> {
    pub mr: MergeRequestId,
    pub seq: i32,
    pub base_oid: &'a str,
    pub merge_base_oid: Option<&'a str>,
    pub head_oid: &'a str,
    pub pushed_by: Option<slath_core::ids::UserId>,
    pub commit_count: i32,
    pub mode: &'a str,
    pub mode_reason: Option<&'a str>,
    /// Its commits a bot brought, and those with trailers that say an
    /// agent took part (for list filters).
    pub observed_commits: i32,
    pub claimed_commits: i32,
    /// The folders its whole diff changes; `None` when they couldn't be
    /// read.
    pub dirs: Option<Vec<String>>,
}

pub async fn insert_revision(
    exec: impl PgExecutor<'_>,
    r: &NewRevision<'_>,
) -> Result<uuid::Uuid, DbError> {
    let id = uuid::Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO mr_revisions (id, mr_id, seq, base_oid, merge_base_oid, head_oid, pushed_by,
             commit_count, mode, mode_reason, observed_commits, claimed_commits, dirs)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        id,
        r.mr.as_uuid(),
        r.seq,
        r.base_oid,
        r.merge_base_oid,
        r.head_oid,
        r.pushed_by.map(|u| *u.as_uuid()),
        r.commit_count,
        r.mode,
        r.mode_reason,
        r.observed_commits,
        r.claimed_commits,
        r.dirs.as_deref()
    )
    .execute(exec)
    .await?;
    Ok(id)
}

/// Every revision, oldest first.
pub async fn revisions(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<Revision>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT v.id, v.seq, v.base_oid, v.merge_base_oid, v.head_oid, n.name::text AS pushed_by,
                  v.commit_count, v.mode, v.mode_reason, v.created_at
           FROM mr_revisions v LEFT JOIN users u ON u.id = v.pushed_by AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE v.mr_id = $1 ORDER BY v.seq"#,
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Revision {
            id: r.id,
            seq: r.seq,
            base_oid: r.base_oid,
            merge_base_oid: r.merge_base_oid,
            head_oid: r.head_oid,
            pushed_by: r.pushed_by,
            commit_count: r.commit_count,
            mode: r.mode,
            mode_reason: r.mode_reason,
            created_at: r.created_at,
        })
        .collect())
}

/// Users assigned to a merge request, by name.
pub async fn assignees(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT n.name::text AS "name!" FROM mr_assignees a JOIN users u ON u.id = a.user_id
           JOIN namespaces n ON n.id = u.namespace_id WHERE a.mr_id = $1 ORDER BY 1"#,
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

pub async fn add_assignee(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    user: slath_core::ids::UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_assignees (mr_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        mr.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn add_reviewer(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    user: slath_core::ids::UserId,
    by: slath_core::ids::UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_reviewers (id, mr_id, user_id, requested_by) VALUES ($1, $2, $3, $4)
         ON CONFLICT (mr_id, user_id) WHERE user_id IS NOT NULL DO UPDATE SET state = 'requested',
             requested_at = CASE WHEN mr_reviewers.state = 'requested' THEN mr_reviewers.requested_at ELSE now() END",
        uuid::Uuid::now_v7(),
        mr.as_uuid(),
        user.as_uuid(),
        by.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Labels of a merge request.
pub async fn labels(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Vec<crate::labels::Label>, DbError> {
    let rows = sqlx::query!(
        "SELECT l.id, l.name::text AS \"name!\", l.color, l.description, l.origin FROM mr_labels m
           JOIN labels l ON l.id = m.label_id WHERE m.mr_id = $1 ORDER BY l.name",
        mr.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| crate::labels::Label {
            id: r.id,
            name: r.name,
            color: r.color,
            description: r.description,
            origin: r.origin,
            open_issues: 0,
        })
        .collect())
}

pub async fn add_label(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    label: uuid::Uuid,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_labels (mr_id, label_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        mr.as_uuid(),
        label
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// `(number, title, state)` of merge requests by number (reference
/// rendering).
pub async fn titles(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    numbers: &[i32],
) -> Result<Vec<(i32, String, String)>, DbError> {
    let rows = sqlx::query!(
        "SELECT number, title, state FROM merge_requests WHERE repo_id = $1 AND number = ANY($2)",
        repo.as_uuid(),
        numbers
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.number, r.title, r.state))
        .collect())
}

/// Merge requests of a repository merged as `oid` (what a merge wrote to
/// the target branch).
pub async fn merged_as(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    oid: &str,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        "SELECT id FROM merge_requests WHERE repo_id = $1 AND state = 'merged' AND merged_oid = $2",
        repo.as_uuid(),
        oid
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// Merge when ready, as set on a merge request.
#[derive(Debug, Clone)]
pub struct AutoMerge {
    pub strategy: String,
    pub by_id: Option<slath_core::ids::UserId>,
    pub by: Option<String>,
    pub at: time::OffsetDateTime,
    /// The commit whoever set it has seen, the only one it merges.
    pub head_oid: Option<String>,
}

/// What [`take_auto_merge`] cleared.
#[derive(Debug, Clone)]
pub struct TakenAutoMerge {
    pub strategy: String,
    pub by: Option<slath_core::ids::UserId>,
    pub head_oid: Option<String>,
}

/// The merge-when-ready setting of a merge request, if any.
pub async fn auto_merge(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<AutoMerge>, DbError> {
    let mut set = auto_merges_of(exec, &[*mr.as_uuid()]).await?;
    Ok(set.pop().map(|(_, set)| set))
}

/// The merge-when-ready settings of those of these merge requests that have
/// one.
pub async fn auto_merges_of(
    exec: impl PgExecutor<'_>,
    mrs: &[uuid::Uuid],
) -> Result<Vec<(uuid::Uuid, AutoMerge)>, DbError> {
    let set = sqlx::query!(
        r#"SELECT m.id AS "id!", m.auto_merge_strategy AS "strategy!", m.auto_merge_by, n.name::text AS by_name,
                  m.auto_merge_set_at AS "at!", m.auto_merge_head_oid
           FROM merge_requests m LEFT JOIN users u ON u.id = m.auto_merge_by AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE m.id = ANY($1) AND m.auto_merge_strategy IS NOT NULL"#,
        mrs
    )
    .fetch_all(exec)
    .await?;
    let set = set.into_iter().map(|r| {
        let set = AutoMerge {
            strategy: r.strategy,
            by_id: r.auto_merge_by.map(slath_core::ids::UserId::from_uuid),
            by: r.by_name,
            at: r.at,
            head_oid: r.auto_merge_head_oid,
        };
        (r.id, set)
    });
    Ok(set.collect())
}

/// Keeps others from changing the merge request until the transaction
/// ends. Merging it and recording a revision both begin with this, so they
/// happen one after the other and lock everything else in the same order.
pub async fn lock(exec: impl PgExecutor<'_>, id: MergeRequestId) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT id FROM merge_requests WHERE id = $1 FOR NO KEY UPDATE",
        id.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(())
}

/// Sets merge when ready for the commit `head` (replacing an earlier
/// setting).
pub async fn set_auto_merge(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    by: slath_core::ids::UserId,
    strategy: &str,
    head: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_requests SET auto_merge_strategy = $2, auto_merge_by = $3, auto_merge_set_at = now(),
             auto_merge_head_oid = $4
         WHERE id = $1",
        mr.as_uuid(),
        strategy,
        by.as_uuid(),
        head
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Moves merge when ready to the commit `head` if `by` has set it.
/// Returns whether it did.
pub async fn move_auto_merge(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    by: slath_core::ids::UserId,
    head: &str,
) -> Result<bool, DbError> {
    let moved = sqlx::query!(
        "UPDATE merge_requests SET auto_merge_head_oid = $3
         WHERE id = $1 AND auto_merge_by = $2 AND auto_merge_strategy IS NOT NULL",
        mr.as_uuid(),
        by.as_uuid(),
        head
    )
    .execute(exec)
    .await?;
    Ok(moved.rows_affected() > 0)
}

/// Clears merge when ready and returns what was set: only one caller gets
/// it, so a merge it leads to happens once.
pub async fn take_auto_merge(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<TakenAutoMerge>, DbError> {
    let r = sqlx::query!(
        r#"UPDATE merge_requests m SET auto_merge_strategy = NULL, auto_merge_by = NULL,
               auto_merge_set_at = NULL, auto_merge_head_oid = NULL
           FROM (SELECT id, auto_merge_strategy, auto_merge_by, auto_merge_head_oid FROM merge_requests
                 WHERE id = $1 AND auto_merge_strategy IS NOT NULL FOR UPDATE) old
           WHERE m.id = old.id
           RETURNING old.auto_merge_strategy AS "strategy!", old.auto_merge_by, old.auto_merge_head_oid"#,
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?;
    Ok(r.map(|r| TakenAutoMerge {
        strategy: r.strategy,
        by: r.auto_merge_by.map(slath_core::ids::UserId::from_uuid),
        head_oid: r.auto_merge_head_oid,
    }))
}

/// Open merge requests of a repository with merge when ready set.
pub async fn auto_merges(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        "SELECT id FROM merge_requests
         WHERE repo_id = $1 AND state = 'open' AND auto_merge_strategy IS NOT NULL",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// Marks a merge request merged.
pub async fn set_merged(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    by: Option<slath_core::ids::UserId>,
    strategy: &str,
    merged_oid: &str,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE merge_requests SET state = 'merged', merged_at = now(), merged_by = $2,
             merge_strategy = $3, merged_oid = $4, updated_at = now()
         WHERE id = $1 AND state = 'open'",
        mr.as_uuid(),
        by.map(|u| *u.as_uuid()),
        strategy,
        merged_oid
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Holds the merge lock of a target branch until the transaction ends.
pub async fn lock_target(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    target: &str,
) -> Result<(), DbError> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        format!("merge:{}:{target}", repo.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Open merge requests that target `branch` of `repo`.
pub async fn open_by_target(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    branch: &str,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        "SELECT id FROM merge_requests WHERE repo_id = $1 AND target_branch = $2 AND state = 'open'",
        repo.as_uuid(),
        branch
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// The open merge requests into a repository.
pub async fn open_ids(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<MergeRequestId>, DbError> {
    let rows = sqlx::query_scalar!(
        "SELECT id FROM merge_requests WHERE repo_id = $1 AND state = 'open'",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(MergeRequestId::from_uuid).collect())
}

/// Records (or, with `None`, clears) what push protection found in a fork
/// MR's source head.
pub async fn set_source_findings(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    findings: Option<&serde_json::Value>,
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE merge_requests SET source_findings = $2 WHERE id = $1",
        id.as_uuid(),
        findings
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Open merge requests into `repo` whose source head push protection held
/// back.
pub async fn held_back(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<MergeRequestId>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM merge_requests
          WHERE repo_id = $1 AND state = 'open' AND source_findings IS NOT NULL",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?
    .into_iter()
    .map(MergeRequestId::from_uuid)
    .collect())
}

/// An open merge request from a repository into another one that allows
/// edits by maintainers.
#[derive(Debug, Clone)]
pub struct EditableSource {
    pub id: MergeRequestId,
    pub target: RepoId,
    pub source_ref: Vec<u8>,
    pub author: Option<slath_core::ids::UserId>,
}

/// Open merge requests from `source` into other repositories that allow
/// edits by maintainers.
pub async fn maintainer_editable(
    exec: impl PgExecutor<'_>,
    source: RepoId,
) -> Result<Vec<EditableSource>, DbError> {
    let rows = sqlx::query!(
        "SELECT id, repo_id, source_ref, author_id FROM merge_requests
          WHERE source_repo_id = $1 AND repo_id <> $1 AND state = 'open'
            AND allow_maintainer_edits ORDER BY number",
        source.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| EditableSource {
            id: MergeRequestId::from_uuid(r.id),
            target: RepoId::from_uuid(r.repo_id),
            source_ref: r.source_ref,
            author: r.author_id.map(slath_core::ids::UserId::from_uuid),
        })
        .collect())
}

/// Sets whether a merge request allows edits by maintainers.
pub async fn set_allow_maintainer_edits(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    allow: bool,
) -> Result<bool, DbError> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET allow_maintainer_edits = $2, updated_at = now()
          WHERE id = $1 AND allow_maintainer_edits <> $2",
        id.as_uuid(),
        allow
    )
    .execute(exec)
    .await?
    .rows_affected()
        > 0)
}

/// Numbers of the open fork merge requests into `repo` whose branch
/// `mr/<n>` `user` is involved in: requested reviewer (directly or through
/// a team), assignee, or someone who chose "Check out".
pub async fn involved_fork_mrs(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    user: slath_core::ids::UserId,
) -> Result<Vec<i32>, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT m.number FROM merge_requests m
           WHERE m.repo_id = $1 AND m.state = 'open'
             AND m.source_repo_id IS NOT NULL AND m.source_repo_id <> m.repo_id
             AND (EXISTS (SELECT 1 FROM mr_reviewers r
                          LEFT JOIN team_members t ON t.team_id = r.team_id
                          WHERE r.mr_id = m.id AND r.state <> 'removed'
                            AND (r.user_id = $2 OR t.user_id = $2))
                  OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = $2)
                  OR EXISTS (SELECT 1 FROM mr_checkouts c WHERE c.mr_id = m.id AND c.user_id = $2))
           ORDER BY m.number"#,
        repo.as_uuid(),
        user.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// Records that `user` chose "Check out" on a merge request.
pub async fn add_checkout(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
    user: slath_core::ids::UserId,
) -> Result<(), DbError> {
    sqlx::query!(
        "INSERT INTO mr_checkouts (mr_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        mr.as_uuid(),
        user.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(())
}

/// Numbers of the open fork merge requests into `repo` that allow edits by
/// maintainers.
pub async fn maintainer_editable_into(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<i32>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT number FROM merge_requests
         WHERE repo_id = $1 AND state = 'open' AND allow_maintainer_edits
           AND source_repo_id IS NOT NULL AND source_repo_id <> repo_id
         ORDER BY number",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}

/// Who stands behind one merge request's content: its text's origin, its
/// author's name, and everyone recorded as pushing one of its revisions.
#[derive(Debug, Clone)]
pub struct ContentSources {
    pub number: i32,
    pub origin: Origin,
    pub author: Option<String>,
    pub pushers: Vec<slath_core::ids::UserId>,
}

/// [`ContentSources`] of every merge request into `repo`.
pub async fn content_sources(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<ContentSources>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT m.number, m.origin, n.name::text AS author,
                  COALESCE(array_agg(DISTINCT r.pushed_by)
                      FILTER (WHERE r.pushed_by IS NOT NULL), '{}') AS "pushers!: Vec<uuid::Uuid>"
           FROM merge_requests m
           LEFT JOIN users u ON u.id = m.author_id
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN mr_revisions r ON r.mr_id = m.id
           WHERE m.repo_id = $1
           GROUP BY m.id, n.name
           ORDER BY m.number"#,
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| ContentSources {
            number: r.number,
            origin: Origin::parse(&r.origin).unwrap_or(Origin::Anonymous),
            author: r.author,
            pushers: r
                .pushers
                .into_iter()
                .map(slath_core::ids::UserId::from_uuid)
                .collect(),
        })
        .collect())
}

/// Makes `user` the accountable person (`how`: `taken` or `accepted`) and
/// ends any pending handover. With `offered`, only while the pending
/// handover still waits for `user`. Whether it changed.
pub async fn set_accountable(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    user: slath_core::ids::UserId,
    how: &str,
    offered: bool,
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "UPDATE merge_requests
            SET accountable_id = $2, accountable_how = $3, accountable_offer_id = NULL
          WHERE id = $1 AND state = 'open' AND (NOT $4 OR accountable_offer_id = $2)",
        id.as_uuid(),
        user.as_uuid(),
        how,
        offered
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Sets or clears the person a handover waits for. With `expected`, only
/// while the pending handover is that one. Whether it changed.
pub async fn set_accountable_offer(
    exec: impl PgExecutor<'_>,
    id: MergeRequestId,
    to: Option<slath_core::ids::UserId>,
    expected: Option<slath_core::ids::UserId>,
) -> Result<bool, DbError> {
    let r = sqlx::query!(
        "UPDATE merge_requests SET accountable_offer_id = $2
          WHERE id = $1 AND state = 'open'
            AND ($3::uuid IS NULL OR accountable_offer_id = $3)",
        id.as_uuid(),
        to.map(|u| *u.as_uuid()),
        expected.map(|u| *u.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Whether `author` has a merged merge request in `repo`.
pub async fn author_has_merged(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    author: slath_core::ids::UserId,
) -> Result<bool, DbError> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM merge_requests
                          WHERE repo_id = $1 AND author_id = $2 AND state = 'merged') AS "found!""#,
        repo.as_uuid(),
        author.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok(found)
}

/// The merge requests of `repo` merged within `days`, newest first, at
/// most `limit`.
pub async fn recently_merged(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    days: i32,
    limit: i64,
) -> Result<Vec<MergeRequest>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.repo_id, m.number, m.author_id, n.name::text AS author, m.title, m.description,
                  m.draft, m.attention, m.origin, m.target_branch, m.source_repo_id, m.source_ref, m.allow_maintainer_edits,
                  m.state, m.milestone_id, m.delete_source_on_merge, m.merged_at, m.merged_oid, m.closed_at, m.source_findings,
                  m.accountable_id, m.accountable_how, m.accountable_offer_id, m.close_reason,
                  m.created_at, m.updated_at,
                  (SELECT count(*) FROM comments c WHERE c.subject_kind = 'merge_request' AND c.subject_id = m.id
                     AND c.deleted_at IS NULL) AS "comments!",
                  (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS head_oid,
                  (SELECT count(*)::int FROM mr_revisions v WHERE v.mr_id = m.id) AS "revisions!"
           FROM merge_requests m LEFT JOIN users u ON u.id = m.author_id AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           WHERE m.repo_id = $1 AND m.state = 'merged'
             AND m.merged_at > now() - make_interval(days => $2)
           ORDER BY m.merged_at DESC LIMIT $3"#,
        repo.as_uuid(),
        days,
        limit
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| to_mr!(r)).collect())
}

/// The open merge requests of a repository as project counts need them:
/// the tone of each one's current readiness (`None` while not computed)
/// and the folders its current revision changes (`None` while not known).
pub async fn open_tones_and_dirs(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
) -> Result<Vec<(Option<String>, Option<Vec<String>>)>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT r.tone AS "tone?",
                  (SELECT v.dirs FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1) AS dirs
           FROM merge_requests m
           LEFT JOIN mr_readiness r ON r.mr_id = m.id
             AND r.built_generation = r.generation AND r.built_format = $2
           WHERE m.repo_id = $1 AND m.state = 'open'"#,
        repo.as_uuid(),
        crate::mr_readiness::FORMAT,
    )
    .fetch_all(exec)
    .await?;
    Ok(rows.into_iter().map(|r| (r.tone, r.dirs)).collect())
}

/// The folders a merge request's current revision changes; `None` while
/// not known.
pub async fn current_dirs(
    exec: impl PgExecutor<'_>,
    mr: MergeRequestId,
) -> Result<Option<Vec<String>>, DbError> {
    Ok(sqlx::query_scalar!(
        "SELECT dirs FROM mr_revisions WHERE mr_id = $1 ORDER BY seq DESC LIMIT 1",
        mr.as_uuid()
    )
    .fetch_optional(exec)
    .await?
    .flatten())
}
