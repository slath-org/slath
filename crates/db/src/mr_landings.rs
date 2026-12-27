// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What landed with less than the full review, until a person has looked at
//! it.

use slath_core::ids::{MergeRequestId, RepoId, UserId};
use sqlx::PgExecutor;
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
    /// `independent`, `accountable`, or `none`.
    pub review: &'a str,
    /// Why it's listed: any of `tier`, `accountable`, and `one_maintainer`.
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
             before_oid, after_oid, tier, review, reasons, landed_by, accountable_id)
         SELECT $1, $2, $3, 1 + (SELECT count(*)::int FROM mr_landings WHERE mr_id = $3), $4, $5,
             $6, $7, $8, $9, $10, $11, $12",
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
        new.accountable.map(|user| *user.as_uuid())
    )
    .execute(exec)
    .await?;
    Ok(())
}
