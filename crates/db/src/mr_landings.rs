// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What landed: with less than the full review, until a person has looked at
//! it, and how it turned out.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

#[derive(Debug, Clone)]
pub struct NewLanding<'a> {
    pub repo: RepoId,
    pub mr: MergeRequestId,
    pub revision: i32,
    pub target_branch: &'a str,
    /// What the target pointed to before and after.
    pub before: &'a str,
    pub after: &'a str,
    pub tier: Option<&'a str>,
    /// The tier that a check proposed instead.
    pub proposed_tier: Option<&'a str>,
    /// `independent`, `accountable`, or `none`.
    pub review: &'a str,
    /// Why it's still to review: any of `tier`, `accountable`, and
    /// `one_maintainer`. Empty if it had the full review.
    pub reasons: &'a [&'a str],
    pub landed_by: UserId,
    pub accountable: Option<UserId>,
}

/// Records it in the merge's transaction, which holds the target's lock, so
/// two parts of one stack never take the same number.
pub async fn insert(exec: impl PgExecutor<'_>, new: &NewLanding<'_>) -> Result<(), DbError> {
    let reasons: Vec<String> = new.reasons.iter().map(|&why| why.to_owned()).collect();
    sqlx::query!(
        "INSERT INTO mr_landings (id, repo_id, mr_id, number, revision_seq, target_branch,
             before_oid, after_oid, tier, review, reasons, landed_by, accountable_id,
             proposed_tier)
         SELECT $1, $2, $3, 1 + (SELECT count(*)::int FROM mr_landings WHERE mr_id = $3), $4, $5,
             $6, $7, $8, $9, $10, $11, $12, $13",
        Uuid::now_v7(),
        new.repo.as_uuid(),
        new.mr.as_uuid(),
        new.revision,
        new.target_branch,
        new.before,
        new.after,
        new.tier,
        new.review,
        &reasons,
        new.landed_by.as_uuid(),
        new.accountable.map(|user| *user.as_uuid()),
        new.proposed_tier
    )
    .execute(exec)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Landing {
    /// The number of its merge request.
    pub mr: i32,
    /// Counts up in the merge request.
    pub number: i32,
    pub revision: i32,
    pub target_branch: String,
    pub before: String,
    pub after: String,
    pub tier: Option<String>,
    /// The tier that a check proposed. It was never applied.
    pub proposed_tier: Option<String>,
    pub review: String,
    pub reasons: Vec<String>,
    pub landed_by: Option<String>,
    pub landed_at: OffsetDateTime,
    /// Their ID too, since they can't review it.
    pub accountable_id: Option<UserId>,
    pub accountable: Option<String>,
    pub reviewed: Option<Reviewed>,
    pub outcome: Became,
}

/// What became of it.
#[derive(Debug, Clone, Default)]
pub struct Became {
    /// `reverted` or `changed_again`.
    pub what: Option<String>,
    /// The commit on the target that did it, its merge request, if any, and
    /// when Slath saw it.
    pub commit: Option<String>,
    pub mr: Option<i32>,
    pub at: Option<OffsetDateTime>,
    /// Something was too large to compare.
    pub is_incomplete: bool,
    /// So little time has passed that a change of its lines still counts.
    pub is_open: bool,
}

impl Became {
    /// `reverted`, `changed_again`, `unknown`, `open`, or `held`.
    #[must_use]
    pub fn state(&self) -> &'static str {
        match self.what.as_deref() {
            Some("reverted") => "reverted",
            Some(_) => "changed_again",
            None if self.is_incomplete => "unknown",
            None if self.is_open => "open",
            None => "held",
        }
    }
}

/// That a person has looked at it since.
#[derive(Debug, Clone)]
pub struct Reviewed {
    pub at: OffsetDateTime,
    /// Missing once that account is gone.
    pub by: Option<String>,
    pub files_total: i32,
    /// How many of them they had marked as viewed.
    pub files_viewed: i32,
}

/// Which ones to list: those of a repository, or only of these merge
/// requests, and only those that somebody has reviewed since (`true`), or
/// that still wait for it (`false`). What was reverted doesn't.
#[derive(Debug, Clone, Copy)]
pub struct Filter<'a> {
    pub repo: RepoId,
    pub mrs: Option<&'a [MergeRequestId]>,
    pub is_reviewed: Option<bool>,
    /// For how many days a change of its lines counts as an outcome.
    pub window: i32,
}

/// The ones that landed first come first.
pub async fn list(
    exec: impl PgExecutor<'_>,
    which: Filter<'_>,
    (offset, limit): (i64, i64),
) -> Result<Vec<Landing>, DbError> {
    let mrs: Option<Vec<Uuid>> = which
        .mrs
        .map(|mrs| mrs.iter().map(|mr| *mr.as_uuid()).collect());
    let rows = sqlx::query!(
        r#"SELECT m.number AS mr, l.number, l.revision_seq, l.target_branch, l.before_oid, l.after_oid,
             l.tier, l.proposed_tier, l.review, l.reasons, l.landed_at, l.accountable_id, l.reviewed_at,
             l.files_total, l.files_viewed, bn.name::text AS landed_by,
             an.name::text AS accountable, rn.name::text AS reviewed_by,
             l.outcome, l.outcome_oid, l.outcome_at, l.is_incomplete,
             o.number AS "outcome_mr?",
             l.landed_at > now() - make_interval(days => $6) AS "is_open!"
         FROM mr_landings l
         JOIN merge_requests m ON m.id = l.mr_id
         LEFT JOIN merge_requests o ON o.id = l.outcome_mr_id
         LEFT JOIN users b ON b.id = l.landed_by AND b.state <> 'deleted'
         LEFT JOIN namespaces bn ON bn.id = b.namespace_id
         LEFT JOIN users a ON a.id = l.accountable_id AND a.state <> 'deleted'
         LEFT JOIN namespaces an ON an.id = a.namespace_id
         LEFT JOIN users r ON r.id = l.reviewed_by AND r.state <> 'deleted'
         LEFT JOIN namespaces rn ON rn.id = r.namespace_id
         WHERE l.repo_id = $1 AND ($2::uuid[] IS NULL OR l.mr_id = ANY($2))
             AND ($3::bool IS NULL
                 OR ((l.reviewed_at IS NOT NULL) = $3 AND cardinality(l.reasons) > 0
                     AND ($3 OR l.outcome IS DISTINCT FROM 'reverted')))
         ORDER BY l.landed_at, l.id OFFSET $4 LIMIT $5"#,
        which.repo.as_uuid(),
        mrs.as_deref(),
        which.is_reviewed,
        offset,
        limit,
        which.window
    )
    .fetch_all(exec)
    .await?;
    let landing = rows.into_iter().map(|r| Landing {
        mr: r.mr,
        number: r.number,
        revision: r.revision_seq,
        target_branch: r.target_branch,
        before: r.before_oid,
        after: r.after_oid,
        tier: r.tier,
        proposed_tier: r.proposed_tier,
        review: r.review,
        reasons: r.reasons,
        landed_by: r.landed_by,
        landed_at: r.landed_at,
        accountable_id: r.accountable_id.map(UserId::from_uuid),
        accountable: r.accountable,
        reviewed: r.reviewed_at.map(|at| Reviewed {
            at,
            by: r.reviewed_by,
            files_total: r.files_total.unwrap_or(0),
            files_viewed: r.files_viewed.unwrap_or(0),
        }),
        outcome: Became {
            what: r.outcome,
            commit: r.outcome_oid,
            mr: r.outcome_mr,
            at: r.outcome_at,
            is_incomplete: r.is_incomplete,
            is_open: r.is_open,
        },
    });
    Ok(landing.collect())
}

/// Marks one as reviewed; `false` if it was already, or doesn't exist.
pub async fn mark_reviewed(
    exec: impl PgExecutor<'_>,
    (mr, number): (MergeRequestId, i32),
    by: UserId,
    (viewed, total): (i32, i32),
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "UPDATE mr_landings SET reviewed_at = now(), reviewed_by = $3, files_viewed = $4,
             files_total = $5
         WHERE mr_id = $1 AND number = $2 AND reviewed_at IS NULL",
        mr.as_uuid(),
        number,
        by.as_uuid(),
        viewed,
        total
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// How many merge requests of a repository have some that nobody has
/// reviewed.
pub async fn count_open(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<i64, DbError> {
    let count = sqlx::query_scalar!(
        r#"SELECT count(DISTINCT mr_id) AS "count!" FROM mr_landings
         WHERE repo_id = $1 AND reviewed_at IS NULL AND cardinality(reasons) > 0
             AND outcome IS DISTINCT FROM 'reverted'"#,
        repo.as_uuid()
    )
    .fetch_one(exec)
    .await?;
    Ok(count)
}

/// One to remind people of.
#[derive(Debug, Clone, Copy)]
pub struct Due {
    pub mr: MergeRequestId,
    pub accountable: Option<UserId>,
}

/// Those that nobody has reviewed by the last age at which their repository
/// sends reminders, the oldest first. Each is returned once.
pub async fn take_due(exec: impl PgExecutor<'_>, limit: i64) -> Result<Vec<Due>, DbError> {
    let rows = sqlx::query!(
        "UPDATE mr_landings SET reminded_at = now() WHERE id IN (
             SELECT l.id FROM mr_landings l JOIN repositories r ON r.id = l.repo_id
             WHERE l.reviewed_at IS NULL AND l.reminded_at IS NULL
                 AND cardinality(l.reasons) > 0 AND l.outcome IS DISTINCT FROM 'reverted'
                 AND r.deleted_at IS NULL
                 AND l.landed_at <= now() - make_interval(
                     days => r.review_reminder_days[cardinality(r.review_reminder_days)])
             ORDER BY l.landed_at LIMIT $1 FOR UPDATE OF l SKIP LOCKED)
         RETURNING mr_id, accountable_id",
        limit
    )
    .fetch_all(exec)
    .await?;
    let due = rows.into_iter().map(|r| Due {
        mr: MergeRequestId::from_uuid(r.mr_id),
        accountable: r.accountable_id.map(UserId::from_uuid),
    });
    Ok(due.collect())
}
