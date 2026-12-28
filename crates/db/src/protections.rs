// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Branch protection rules.

use slath_core::ids::RepoId;
use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    pub id: uuid::Uuid,
    pub pattern: String,
    pub block_force_push: bool,
    pub block_deletion: bool,
    pub require_mr: bool,
    /// `write`, `maintain`, `admin`, or `nobody`.
    pub push_role: String,
    pub required_approvals: i32,
    pub dismiss_stale_approvals: bool,
    pub require_resolved_threads: bool,
    pub require_up_to_date: bool,
    pub bots_count_as_approvers: bool,
    /// Status contexts that must be `success` on the commit that lands.
    pub required_status_contexts: Vec<String>,
    /// Statuses on the merge request's head count for rebase and merge
    /// commits too.
    pub statuses_on_head_ok: bool,
    /// Context -> the user IDs (as strings) whose statuses count.
    pub status_reporters: serde_json::Value,
    /// Context -> what it applies to (`{projects, classes, paths}`); a
    /// context without an entry is always required.
    pub status_applies_to: serde_json::Value,
    /// The required contexts that `skipped` meets.
    pub status_skipped_ok: Vec<String>,
    /// Any new revision makes earlier approvals stale.
    pub dismiss_approvals_on_new_revision: bool,
    /// Bots that may merge into and push to matching branches.
    pub bot_merge_allowlist: Vec<uuid::Uuid>,
    /// A bot's merge request marked ready reaches its reviewers only once
    /// the required checks pass on its head.
    pub ready_waits_for_checks: bool,
    /// The one-maintainer policy: while one person has write access, their
    /// own review of the exact head counts in place of approvals.
    pub single_maintainer: bool,
    /// Facts of a merge request's diff that need an approval by a person.
    pub fact_rules: Vec<String>,
    /// Every changed file viewed by a counting approver.
    pub require_viewed_files: bool,
    /// Path classes whose changes need an approval by one of the listed
    /// users or members of the listed teams: `[{class, users, teams}]`.
    pub class_rules: serde_json::Value,
    /// Review tiers, most demanding first (`slath_core::tiers::Tier`, with
    /// reporters as user IDs).
    pub tiers: serde_json::Value,
    /// The status that proposes one of them, which is only compared:
    /// `{context, reporters}`, with reporters as user IDs.
    pub proposed_tier: Option<serde_json::Value>,
    /// The owners of every touched area approve.
    pub require_owners: bool,
    /// A team whose members may approve for any owner.
    pub owners_override: Option<uuid::Uuid>,
    /// Changes land through the merge queue, where an entry may wait so
    /// long for its checks.
    pub merge_queue_minutes: Option<i32>,
    /// Changes to different projects don't wait for each other there.
    pub merge_queue_lanes: bool,
    /// The status whose reported targets make them wait, too:
    /// `{context, reporters}`, with reporters as user IDs.
    pub merge_queue_targets: Option<serde_json::Value>,
    /// So many of them may be tested as one commit when many wait.
    pub merge_queue_batch: Option<i32>,
    pub created_at: OffsetDateTime,
}

pub struct NewProtection<'a> {
    pub pattern: &'a str,
    pub block_force_push: bool,
    pub block_deletion: bool,
    pub require_mr: bool,
    pub push_role: &'a str,
    pub required_approvals: i32,
    pub dismiss_stale_approvals: bool,
    pub require_resolved_threads: bool,
    pub require_up_to_date: bool,
    pub bots_count_as_approvers: bool,
    pub required_status_contexts: &'a [String],
    pub statuses_on_head_ok: bool,
    pub status_reporters: &'a serde_json::Value,
    pub status_applies_to: &'a serde_json::Value,
    pub status_skipped_ok: &'a [String],
    pub dismiss_approvals_on_new_revision: bool,
    pub bot_merge_allowlist: &'a [uuid::Uuid],
    pub ready_waits_for_checks: bool,
    pub single_maintainer: bool,
    pub fact_rules: &'a [String],
    pub require_viewed_files: bool,
    pub class_rules: &'a serde_json::Value,
    pub tiers: &'a serde_json::Value,
    pub proposed_tier: Option<&'a serde_json::Value>,
    pub require_owners: bool,
    pub owners_override: Option<uuid::Uuid>,
    pub merge_queue_minutes: Option<i32>,
    pub merge_queue_lanes: bool,
    pub merge_queue_targets: Option<&'a serde_json::Value>,
    pub merge_queue_batch: Option<i32>,
}

pub async fn list(exec: impl PgExecutor<'_>, repo: RepoId) -> Result<Vec<Protection>, DbError> {
    let rows = sqlx::query_as!(
        Protection,
        "SELECT id, pattern, block_force_push, block_deletion, require_mr, push_role,
                required_approvals, dismiss_stale_approvals, require_resolved_threads,
                require_up_to_date, bots_count_as_approvers, required_status_contexts,
                statuses_on_head_ok, status_reporters, dismiss_approvals_on_new_revision, bot_merge_allowlist,
                ready_waits_for_checks, single_maintainer, fact_rules, require_viewed_files,
                class_rules, tiers, require_owners, owners_override, status_applies_to,
                status_skipped_ok, merge_queue_minutes, merge_queue_lanes, merge_queue_targets,
                merge_queue_batch, proposed_tier, created_at
         FROM branch_protections WHERE repo_id = $1 ORDER BY pattern",
        repo.as_uuid()
    )
    .fetch_all(exec)
    .await?;
    Ok(rows)
}

/// Creates or replaces the rule for `pattern`.
pub async fn upsert(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    p: &NewProtection<'_>,
) -> Result<uuid::Uuid, DbError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO branch_protections (id, repo_id, pattern, block_force_push, block_deletion, require_mr, push_role,
             required_approvals, dismiss_stale_approvals, require_resolved_threads, require_up_to_date,
             bots_count_as_approvers, required_status_contexts, statuses_on_head_ok, status_reporters,
             dismiss_approvals_on_new_revision, bot_merge_allowlist, ready_waits_for_checks, single_maintainer,
             fact_rules, require_viewed_files, class_rules, tiers, require_owners, owners_override,
             status_applies_to, status_skipped_ok, merge_queue_minutes, proposed_tier,
             merge_queue_lanes, merge_queue_targets, merge_queue_batch)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19,
             $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32)
         ON CONFLICT (repo_id, pattern) DO UPDATE SET block_force_push = EXCLUDED.block_force_push,
             block_deletion = EXCLUDED.block_deletion, require_mr = EXCLUDED.require_mr,
             push_role = EXCLUDED.push_role, required_approvals = EXCLUDED.required_approvals,
             dismiss_stale_approvals = EXCLUDED.dismiss_stale_approvals,
             require_resolved_threads = EXCLUDED.require_resolved_threads,
             require_up_to_date = EXCLUDED.require_up_to_date,
             bots_count_as_approvers = EXCLUDED.bots_count_as_approvers,
             required_status_contexts = EXCLUDED.required_status_contexts,
             statuses_on_head_ok = EXCLUDED.statuses_on_head_ok,
             status_reporters = EXCLUDED.status_reporters,
             dismiss_approvals_on_new_revision = EXCLUDED.dismiss_approvals_on_new_revision,
             bot_merge_allowlist = EXCLUDED.bot_merge_allowlist,
             ready_waits_for_checks = EXCLUDED.ready_waits_for_checks,
             single_maintainer = EXCLUDED.single_maintainer,
             fact_rules = EXCLUDED.fact_rules,
             require_viewed_files = EXCLUDED.require_viewed_files,
             class_rules = EXCLUDED.class_rules,
             tiers = EXCLUDED.tiers,
             require_owners = EXCLUDED.require_owners,
             owners_override = EXCLUDED.owners_override,
             status_applies_to = EXCLUDED.status_applies_to,
             status_skipped_ok = EXCLUDED.status_skipped_ok,
             merge_queue_minutes = EXCLUDED.merge_queue_minutes,
             proposed_tier = EXCLUDED.proposed_tier,
             merge_queue_lanes = EXCLUDED.merge_queue_lanes,
             merge_queue_targets = EXCLUDED.merge_queue_targets,
             merge_queue_batch = EXCLUDED.merge_queue_batch
         RETURNING id",
        uuid::Uuid::now_v7(),
        repo.as_uuid(),
        p.pattern,
        p.block_force_push,
        p.block_deletion,
        p.require_mr,
        p.push_role,
        p.required_approvals,
        p.dismiss_stale_approvals,
        p.require_resolved_threads,
        p.require_up_to_date,
        p.bots_count_as_approvers,
        p.required_status_contexts,
        p.statuses_on_head_ok,
        p.status_reporters,
        p.dismiss_approvals_on_new_revision,
        p.bot_merge_allowlist,
        p.ready_waits_for_checks,
        p.single_maintainer,
        p.fact_rules,
        p.require_viewed_files,
        p.class_rules,
        p.tiers,
        p.require_owners,
        p.owners_override,
        p.status_applies_to,
        p.status_skipped_ok,
        p.merge_queue_minutes,
        p.proposed_tier,
        p.merge_queue_lanes,
        p.merge_queue_targets,
        p.merge_queue_batch
    )
    .fetch_one(exec)
    .await?;
    Ok(id)
}

pub async fn delete(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    id: uuid::Uuid,
) -> Result<bool, DbError> {
    let done = sqlx::query!(
        "DELETE FROM branch_protections WHERE id = $1 AND repo_id = $2",
        id,
        repo.as_uuid()
    )
    .execute(exec)
    .await?;
    Ok(done.rows_affected() == 1)
}
