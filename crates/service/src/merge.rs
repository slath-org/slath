// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merging merge requests on the server: fast-forward,
//! rebase, merge commit, and squash, built without a worktree. Rewritten
//! commits keep their headers and author, lose their signatures, and carry
//! their change's display ID. The target moves only by
//! compare-and-swap, retried a few times when someone pushes meanwhile.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject};
use slath_core::ids::UserId;
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::merge::{self, TreeMerge};
use slath_git::refs::RefUpdateError;

use crate::ConflictCode;
use crate::Services;
use crate::conflicts;
use crate::error::{Result, ServiceError};
use crate::merge_queue_steps::Built;
use crate::repos::RepoAccess;

/// How often a merge is rebuilt when the target moved meanwhile.
const ATTEMPTS: usize = 3;

/// What merging takes.
#[derive(Debug, Clone, Default)]
pub struct MergeInput {
    /// `fast-forward`, `rebase`, `merge-commit`, or `squash`; `None`: the
    /// repository's default.
    pub strategy: Option<String>,
    /// The head the person saw; a different current head is refused.
    pub expected_head_oid: String,
    /// For merge commits and squashes.
    pub commit_message: Option<String>,
    /// `None`: the merge request's setting.
    pub delete_source: Option<bool>,
    /// Land only the stack's changes up to this one (its display ID); the
    /// merge request stays open with the rest.
    pub upto_change: Option<String>,
}

/// A merge that may happen.
pub(crate) struct Checked {
    pub user: UserId,
    pub strategy: String,
    /// Only the stack's changes up to there.
    pub prefix: Option<crate::partial_landing::Prefix>,
    pub mb: crate::mr_reviews::Mergeability,
}

fn internal(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::internal(e.to_string())
}

/// An event's detail, with `policy: "one_maintainer"` when the
/// one-maintainer policy met a requirement of the merge.
pub(crate) fn policy_detail(
    mut detail: serde_json::Value,
    by_policy: &[&'static str],
) -> serde_json::Value {
    if !by_policy.is_empty() {
        detail["policy"] = serde_json::json!("one_maintainer");
    }
    detail
}

/// Records who answered for `m` in its merge's transaction: the ledger
/// entry `accountable` (`null` person when nobody did, as after a direct
/// push), and the same in the merged event's `detail`.
pub(crate) async fn record_accountable(
    tx: &mut sqlx::PgConnection,
    m: &MergeRequest,
    actor: Option<UserId>,
    acc: &crate::accountable::Accountable,
    detail: &mut serde_json::Value,
) -> Result<()> {
    let who = acc.json();
    slath_db::mr_ledger::append(
        &mut *tx,
        m.id,
        &slath_db::mr_ledger::NewEntry {
            revision_seq: Some(m.revisions),
            kind: "accountable",
            reason: acc.person.as_ref().map(|p| p.how),
            detail: serde_json::json!({
                "user": acc.id().map(|u| *u.as_uuid()),
                "accountable": who,
            }),
            actor,
            ..Default::default()
        },
    )
    .await?;
    detail["accountable"] = who;
    Ok(())
}

/// The areas an override team's member met, with who did and the team:
/// `null` when none was.
pub(crate) fn owner_overrides(mb: &crate::mr_reviews::Mergeability) -> serde_json::Value {
    let Some(o) = mb.owners.as_ref() else {
        return serde_json::Value::Null;
    };
    let areas: Vec<serde_json::Value> = o
        .areas
        .iter()
        .filter(|a| !a.override_by.is_empty())
        .map(|a| serde_json::json!({"area": a.area, "by": a.override_by}))
        .collect();
    if areas.is_empty() {
        return serde_json::Value::Null;
    }
    serde_json::json!({"team": o.override_team, "areas": areas})
}

/// Records the review a merge had in its transaction: the ledger entry
/// `review` with the tier (`null` without tiers) and the kind of review
/// (`independent`, `accountable`, or `none`), and the same in the merged
/// event's `detail`. What had less than the full review stays on a list
/// until a person has looked at it, and with tiers, everything is kept to
/// see what becomes of it. `before` and `after` are what the target pointed
/// to.
pub(crate) async fn record_review(
    tx: &mut sqlx::PgConnection,
    m: &MergeRequest,
    actor: UserId,
    mb: &crate::mr_reviews::Mergeability,
    (before, after): (&ObjectId, &ObjectId),
    detail: &mut serde_json::Value,
) -> Result<()> {
    let tier = mb.tier.as_ref().map(|t| t.name.clone());
    let overrides = owner_overrides(mb);
    slath_db::mr_ledger::append(
        &mut *tx,
        m.id,
        &slath_db::mr_ledger::NewEntry {
            revision_seq: Some(m.revisions),
            kind: "review",
            reason: Some(mb.review),
            detail: serde_json::json!({
                "tier": tier,
                "review": mb.review,
                "tiers": mb.tier,
                "owners_override": overrides,
            }),
            actor: Some(actor),
            ..Default::default()
        },
    )
    .await?;
    detail["tier"] = serde_json::json!(tier);
    detail["review"] = serde_json::json!(mb.review);
    if mb.to_review_later.is_empty() && tier.is_none() {
        return Ok(());
    }
    let landing = slath_db::mr_landings::NewLanding {
        repo: m.repo_id,
        mr: m.id,
        revision: m.revisions,
        target_branch: &m.target_branch,
        before: before.as_str(),
        after: after.as_str(),
        tier: tier.as_deref(),
        proposed_tier: mb.proposed_tier.as_deref(),
        review: mb.review,
        reasons: &mb.to_review_later,
        landed_by: actor,
        accountable: mb.accountable.id(),
    };
    slath_db::mr_landings::insert(&mut *tx, &landing).await?;
    Ok(())
}

fn oid(s: &str) -> Result<ObjectId> {
    ObjectId::parse(s).map_err(internal)
}

/// Commands that resolve conflicts with the target, for Git and jj.
#[must_use]
pub fn conflict_commands(source: &str, target: &str) -> (String, String) {
    (
        format!(
            "git fetch origin\ngit switch {source}\ngit rebase origin/{target}\n# resolve the conflicts, then: git add <files> && git rebase --continue\ngit push --force-with-lease origin {source}"
        ),
        format!(
            "jj git fetch\njj rebase -b {source} -d {target}@origin\n# resolve the conflicts (jj resolve), then:\njj git push --bookmark {source}"
        ),
    )
}

/// Copy-paste commands (Git, jj) that resolve a conflict jj recorded in
/// the change `change` (its commit `commit`) of a stack on `source` based
/// on `target`. jj resolves it in place and rebases the changes above; Git
/// stops an interactive rebase at the commit, whose `.jjconflict-*` folders
/// hold the conflict's base and sides. Tracking the bookmark makes the
/// fetched changes editable in jj (a no-op for the pusher's own).
pub fn jj_conflict_commands(
    source: &str,
    target: &str,
    change: &str,
    commit: &str,
) -> (String, String) {
    (
        format!(
            "git fetch origin\ngit switch {source}\ngit rebase -i origin/{target}\n# mark commit {commit} as \"edit\"; where the rebase stops, write each\n# conflicted file from the .jjconflict-side-* folders, add them\n# (git add <files>), then:\ngit rm -r --quiet -- '.jjconflict-*' JJ-CONFLICT-README\ngit commit --amend --no-edit && \\\ngit rebase --continue\ngit push --force-with-lease origin {source}"
        ),
        format!(
            "jj git fetch\njj bookmark track {source}@origin\njj new {change}\n# resolve the conflicts (jj resolve), then:\njj squash\njj git push --bookmark {source}"
        ),
    )
}

/// Keeps a merge request as it is until the transaction ends, or fails if it
/// has changed since `m` was read. What's pushed meanwhile waits, and finds
/// it merged.
pub(crate) async fn hold(tx: &mut sqlx::PgConnection, m: &MergeRequest) -> Result<()> {
    slath_db::merge_requests::lock(&mut *tx, m.id).await?;
    match slath_db::merge_requests::get_by_id(&mut *tx, m.id).await? {
        Some(now) if now.state == "open" && now.head_oid == m.head_oid => Ok(()),
        now => Err(conflicts::changed_while_merging(now.as_ref(), m)),
    }
}

impl Services {
    /// `Name <username@users.noreply.host> <time> +0000` for commits the
    /// server writes on someone's behalf.
    pub(crate) async fn identity(&self, subject: &Subject) -> Result<String> {
        let Subject::User { id, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        self.identity_of(*id).await
    }

    /// The commit identity of a user (see [`Self::identity`]).
    pub(crate) async fn identity_of(&self, id: UserId) -> Result<String> {
        let u = slath_db::users::get(&self.pool, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let name: String = u
            .display_name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| u.name.clone())
            .chars()
            .filter(|c| !matches!(c, '<' | '>' | '\n') && !c.is_control())
            .collect();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        Ok(format!(
            "{} <{}> {now} +0000",
            name.trim(),
            self.noreply_address(&u.name)
        ))
    }

    /// The display ID of each commit's change in the current revision, for
    /// the change-id header of rewritten commits.
    pub(crate) async fn change_ids(&self, m: &MergeRequest) -> Result<HashMap<String, String>> {
        let changes: HashMap<uuid::Uuid, String> = slath_db::mr_changes::changes(&self.pool, m.id)
            .await?
            .into_iter()
            .map(|c| (c.id, c.display_id))
            .collect();
        Ok(slath_db::mr_changes::versions(&self.pool, m.id)
            .await?
            .into_iter()
            .filter(|v| v.revision_seq == m.revisions)
            .filter_map(|v| Some((v.commit_oid, changes.get(&v.change_id?)?.clone())))
            .collect())
    }

    /// The strategies the repository allows, and its default.
    pub async fn mr_merge_settings(&self, a: &RepoAccess) -> Result<(Vec<String>, String)> {
        Ok(slath_db::repos::merge_settings(&self.pool, a.repo.id).await?)
    }

    /// Whether the merge request's head merges into the target without
    /// conflicts; the conflicting paths otherwise.
    pub async fn mr_conflicts(&self, m: &MergeRequest) -> Result<Vec<String>> {
        let Some(head) = m.head_oid.as_deref() else {
            return Ok(Vec::new());
        };
        let dir = self.repo_path(m.repo_id);
        let target =
            RefName::branch(m.target_branch.as_bytes()).map_err(|_| internal("bad target"))?;
        let Some(t) = slath_git::refs::read(&self.runner, &dir, &target)
            .await
            .map_err(internal)?
        else {
            return Ok(Vec::new());
        };
        let head = oid(head)?;
        if merge::is_ancestor(&self.runner, &dir, &t, &head)
            .await
            .map_err(internal)?
        {
            return Ok(Vec::new());
        }
        match merge::merge_trees(&self.runner, &dir, None, &t, &head)
            .await
            .map_err(internal)?
        {
            TreeMerge::Clean(_) => Ok(Vec::new()),
            TreeMerge::Conflicts(files) => Ok(files),
        }
    }

    /// Refuses a bot that the target branch's protection doesn't list.
    pub(crate) async fn check_bot_merge(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        branch: &str,
    ) -> Result<()> {
        let rules = slath_db::protections::list(&self.pool, a.repo.id).await?;
        if crate::protections::effective(&rules, branch.as_bytes()).denies_bot(subject) {
            return Err(ServiceError::conflict(
                "Bots can merge into this protected branch only if its protection lists them."
                    .into(),
            ));
        }
        Ok(())
    }

    /// Merges a merge request: checks the head and the requirements,
    /// builds the result, and moves the target by compare-and-swap.
    /// A linked merge request merges only with its group.
    pub async fn merge_mr(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        input: &MergeInput,
    ) -> Result<MergeRequest> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        self.authorize(subject, &a, Action::MrMerge)?;
        if self.mr_linked(m.id).await? {
            return Err(ServiceError::conflict(crate::mr_groups::LINKED.into()));
        }
        self.refuse_queued_target(&m).await?;
        self.merge_one(subject, (a, m), input, None).await
    }

    /// Whether a merge may happen as asked for: the head that was seen, a
    /// strategy that's allowed, and every requirement met.
    pub(crate) async fn check_merge(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        input: &MergeInput,
    ) -> Result<Checked> {
        self.authorize(subject, a, Action::MrMerge)?;
        self.check_bot_merge(subject, a, &m.target_branch).await?;
        let user = match subject {
            Subject::User { id, .. } => *id,
            _ => return Err(ServiceError::Unauthenticated),
        };
        if m.state != "open" {
            return Err(conflicts::not_open(m));
        }
        if m.head_oid.as_deref() != Some(input.expected_head_oid.as_str()) {
            return Err(conflicts::head_moved(m, &input.expected_head_oid));
        }
        let (allowed, default) = slath_db::repos::merge_settings(&self.pool, a.repo.id).await?;
        let strategy = input.strategy.clone().unwrap_or(default);
        if !allowed.contains(&strategy) {
            return Err(ServiceError::invalid(
                "strategy",
                "not_allowed",
                format!(
                    "This repository doesn't allow {strategy}; use {}.",
                    allowed.join(", ")
                ),
            ));
        }
        // Push protection scans what a merge writes that wasn't pushed: the
        // message of merge commits and squashes.
        if strategy == "merge-commit" || strategy == "squash" {
            self.scan_message(a, m, &strategy, input.commit_message.as_deref())
                .await?;
        }
        let prefix = match input.upto_change.as_deref() {
            Some(change) => self.mr_prefix(m, change).await?,
            None => None,
        };
        let mb = self.mr_mergeability_upto(a, m, prefix.as_ref()).await?;
        if !mb.mergeable {
            let unmet: Vec<_> = mb
                .requirements
                .iter()
                .filter(|r| r.state != "met")
                .collect();
            let why: Vec<&str> = unmet.iter().map(|r| r.reason.as_str()).collect();
            let keys: Vec<&str> = unmet.iter().map(|r| r.key).collect();
            return Err(crate::Conflict::new(
                ConflictCode::NotMergeable,
                format!("It can't be merged yet: {}", why.join(" ")),
            )
            .with("requirements", keys)
            .into());
        }
        Ok(Checked {
            user,
            strategy,
            prefix,
            mb,
        })
    }

    /// Merges one merge request (also a group's member, or what the merge
    /// queue has `built` for it).
    pub(crate) async fn merge_one(
        &self,
        subject: &Subject,
        (a, m): (RepoAccess, MergeRequest),
        input: &MergeInput,
        built: Option<&Built>,
    ) -> Result<MergeRequest> {
        let checked = self.check_merge(subject, (&a, &m), input).await?;
        let (user, strategy) = (checked.user, checked.strategy.as_str());
        if let Some(p) = &checked.prefix {
            let how = (strategy, &checked.mb);
            return self
                .land_prefix(subject, (&a, &m), p, how, (input, built), user)
                .await;
        }
        let committer = self.identity(subject).await?;
        let dir = self.repo_path(a.repo.id);
        let target =
            RefName::branch(m.target_branch.as_bytes()).map_err(|_| internal("bad target"))?;
        let head = oid(&input.expected_head_oid)?;
        let ids = self.change_ids(&m).await?;
        let mut tx = self.pool.begin().await.map_err(internal)?;
        slath_db::merge_requests::lock_target(&mut *tx, a.repo.id, &m.target_branch).await?;
        hold(&mut tx, &m).await?;
        if built.is_some() {
            Built::claim(&mut tx, &m).await?;
        }
        let mut landed = None;
        // Signed commits a rebase rewrote: (original, new).
        let mut signatures: Vec<(String, String)> = Vec::new();
        for _ in 0..ATTEMPTS {
            let t = slath_git::refs::read(&self.runner, &dir, &target)
                .await
                .map_err(internal)?
                .ok_or(ServiceError::conflict(
                    "The target branch doesn't exist.".into(),
                ))?;
            signatures.clear();
            let result = match built {
                Some(built) => {
                    signatures.clone_from(&built.signatures);
                    built.on(&t, &m)?.clone()
                }
                None => {
                    self.build(
                        &a,
                        &m,
                        (strategy, &t, &head),
                        &committer,
                        &ids,
                        input.commit_message.as_deref(),
                        &mut signatures,
                    )
                    .await?
                }
            };
            match slath_git::refs::update_cas(&self.runner, &dir, &target, Some(&result), Some(&t))
                .await
            {
                Ok(()) => {
                    landed = Some((t, result));
                    break;
                }
                Err(RefUpdateError::Conflict { .. }) => {}
                Err(e) => return Err(internal(e)),
            }
        }
        let Some((old, result)) = landed else {
            return Err(conflicts::ref_moved(
                &format!("refs/heads/{}", m.target_branch),
                "The target branch kept moving while merging; try again.",
            ));
        };
        let mut detail =
            Self::record_merge(&mut tx, &m, &checked, (&ids, &signatures), (&old, &result)).await?;
        if let Some(built) = built {
            built.landed(&mut tx, (&m, user), &mut detail).await?;
        }
        Self::record_merged(&mut tx, &m, user, &detail).await?;
        tx.commit().await.map_err(internal)?;
        self.record_push(
            a.repo.id,
            Some(user),
            slath_db::refs::Cause::Vouched,
            &[slath_git::ipc::RefUpdate {
                name: target.as_bytes().to_vec(),
                old: old.as_str().to_owned(),
                new: result.as_str().to_owned(),
            }],
        )
        .await?;
        self.after_merge(subject, (&a, &m), &checked, input, &result)
            .await;
        slath_db::merge_requests::get_by_id(&self.pool, m.id)
            .await?
            .ok_or(ServiceError::NotFound)
    }

    /// Records that a merge request has landed whole, in the transaction
    /// that has moved the branch over `result`. Returns the details for its
    /// [event](Self::record_merged).
    pub(crate) async fn record_merge(
        tx: &mut sqlx::PgConnection,
        m: &MergeRequest,
        checked: &Checked,
        (ids, signatures): (&HashMap<String, String>, &[(String, String)]),
        (old, result): (&ObjectId, &ObjectId),
    ) -> Result<serde_json::Value> {
        let Checked {
            user, strategy, mb, ..
        } = checked;
        let user = *user;
        slath_db::merge_requests::set_merged(&mut *tx, m.id, Some(user), strategy, result.as_str())
            .await?;
        slath_db::mr_changes::set_merged(&mut *tx, m.id, m.revisions).await?;
        Self::record_policy(&mut *tx, m, user, &mb.by_policy).await?;
        for (old_c, new_c) in signatures {
            slath_db::mr_ledger::append(
                &mut *tx,
                m.id,
                &slath_db::mr_ledger::NewEntry {
                    revision_seq: Some(m.revisions),
                    kind: "signature_removed",
                    change_id: ids.get(old_c).map(String::as_str),
                    reason: Some("rebase"),
                    detail: serde_json::json!({"commit": old_c, "new_commit": new_c}),
                    actor: Some(user),
                    ..Default::default()
                },
            )
            .await?;
        }
        let mut detail = policy_detail(
            serde_json::json!({"strategy": strategy, "oid": result.as_str(), "target": m.target_branch}),
            &mb.by_policy,
        );
        record_accountable(&mut *tx, m, Some(user), &mb.accountable, &mut detail).await?;
        record_review(&mut *tx, m, user, mb, (old, result), &mut detail).await?;
        Ok(detail)
    }

    pub(crate) async fn record_merged(
        tx: &mut sqlx::PgConnection,
        m: &MergeRequest,
        user: UserId,
        detail: &serde_json::Value,
    ) -> Result<()> {
        slath_db::issues::insert_event(
            tx,
            m.repo_id,
            "merge_request",
            *m.id.as_uuid(),
            Some(user),
            "merged",
            detail,
        )
        .await?;
        Ok(())
    }

    /// What follows once a merge request has landed whole.
    pub(crate) async fn after_merge(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        checked: &Checked,
        input: &MergeInput,
        result: &ObjectId,
    ) {
        self.sync_mr_branch_by_id(m.id).await;
        if input.delete_source.unwrap_or(m.delete_source_on_merge)
            && let Ok(head) = oid(&input.expected_head_oid)
        {
            self.delete_source(subject, a, m, &head).await;
        }
        self.notify_mr(
            Some(checked.user),
            m,
            crate::notifications::MrActivity::Merged,
        )
        .await;
        self.audit(
            subject,
            "mr.merge",
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": m.number, "strategy": checked.strategy, "oid": result.as_str()}),
        )
        .await;
        self.audit_owner_overrides(subject, a, m, &checked.mb).await;
    }

    /// Audits a merge whose owners requirement an override team's member
    /// met (`mr.owners_override`).
    pub(crate) async fn audit_owner_overrides(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
        mb: &crate::mr_reviews::Mergeability,
    ) {
        let overrides = owner_overrides(mb);
        if overrides.is_null() {
            return;
        }
        self.audit(
            subject,
            "mr.owners_override",
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": m.number, "owners_override": overrides}),
        )
        .await;
    }

    /// Refuses a merge or squash message with secrets that block rules
    /// find, unless the repository's push protection is off or warns, or
    /// an allowance or the allowlist lets them through.
    pub(crate) async fn scan_message(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        strategy: &str,
        message: Option<&str>,
    ) -> Result<()> {
        let text = message
            .map(str::to_owned)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| {
                if strategy == "merge-commit" {
                    format!("Merge !{}: {}", m.number, m.title)
                } else {
                    format!("{}\n\n{}", m.title, m.description)
                }
            });
        // Allowances and allowlist fingerprints apply as for a push.
        let blocking: Vec<String> = self
            .blocking_in(&a.repo, &[(None, text.as_bytes())])
            .await?
            .into_iter()
            .map(|f| f.description)
            .collect();
        if blocking.is_empty() {
            return Ok(());
        }
        Err(ServiceError::invalid(
            "commit_message",
            "secret",
            format!(
                "The commit message contains what looks like a secret ({}); remove it, or write another message.",
                blocking.join(", ")
            ),
        ))
    }

    /// The commit the target moves to.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn build(
        &self,
        a: &RepoAccess,
        m: &MergeRequest,
        (strategy, t, head): (&str, &ObjectId, &ObjectId),
        committer: &str,
        ids: &HashMap<String, String>,
        message: Option<&str>,
        signatures: &mut Vec<(String, String)>,
    ) -> Result<ObjectId> {
        let dir = self.repo_path(a.repo.id);
        let r = &self.runner;
        let conflict = |files: Vec<String>| {
            conflicts::merge_conflicts(
                format!(
                    "Merging into {} conflicts in: {}.",
                    m.target_branch,
                    files.join(", ")
                ),
                &files,
            )
        };
        let ff = merge::is_ancestor(r, &dir, t, head)
            .await
            .map_err(internal)?;
        let message = message.map(str::trim).filter(|s| !s.is_empty());
        match strategy {
            "fast-forward" => {
                if !ff {
                    return Err(ServiceError::invalid(
                        "strategy",
                        "not_fast_forward",
                        format!(
                            "{} has commits the branch doesn't; rebase, merge, or squash instead.",
                            m.target_branch
                        ),
                    ));
                }
                Ok(head.clone())
            }
            "rebase" => {
                let base = slath_git::browse::merge_base(r, &dir, t, head)
                    .await
                    .map_err(internal)?;
                let commits = slath_git::browse::log_range(
                    r,
                    &dir,
                    base.as_ref(),
                    head,
                    self.config.limits.review_max_commits + 1,
                )
                .await
                .map_err(internal)?;
                if commits.len() > self.config.limits.review_max_commits
                    || commits.iter().any(|c| c.parents.len() > 1)
                {
                    return Err(ServiceError::invalid(
                        "strategy",
                        "not_rebasable",
                        "This branch has merge commits or too many commits to rebase; merge or squash instead.",
                    ));
                }
                let new = self
                    .rebase_commits(m, &dir, &commits, t, committer, ids, signatures)
                    .await?;
                Ok(new.last().cloned().unwrap_or_else(|| t.clone()))
            }
            "merge-commit" | "squash" => {
                let tree = match merge::merge_trees(r, &dir, None, t, head)
                    .await
                    .map_err(internal)?
                {
                    TreeMerge::Clean(tree) => tree,
                    TreeMerge::Conflicts(files) => return Err(conflict(files)),
                };
                if strategy == "merge-commit" {
                    let text = message.map_or_else(
                        || format!("Merge !{}: {}", m.number, m.title),
                        str::to_owned,
                    );
                    let c = merge::new_commit(
                        &tree,
                        &[t.clone(), head.clone()],
                        committer,
                        committer,
                        None,
                        &text,
                    );
                    return merge::write_commit(r, &dir, &c).await.map_err(internal);
                }
                // Squash: the author of the first commit, one change ID.
                let base = slath_git::browse::merge_base(r, &dir, t, head)
                    .await
                    .map_err(internal)?;
                let commits = slath_git::browse::log_range(r, &dir, base.as_ref(), head, 1_000_000)
                    .await
                    .map_err(internal)?;
                let first = commits
                    .first()
                    .map_or_else(|| head.clone(), |c| c.oid.clone());
                let mut reader = slath_git::ObjectReader::open(r, &dir)
                    .await
                    .map_err(internal)?;
                let author = reader
                    .read_raw_commit(&first)
                    .await
                    .map_err(internal)?
                    .header(b"author")
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .unwrap_or_else(|| committer.to_owned());
                let distinct: std::collections::BTreeSet<&String> = ids.values().collect();
                let change_id = match distinct.into_iter().collect::<Vec<_>>().as_slice() {
                    [one] => (*one).clone(),
                    _ => {
                        let mut bytes = [0u8; 16];
                        getrandom::fill(&mut bytes).map_err(internal)?;
                        slath_core::change_identity::id_from_bytes(&bytes)
                    }
                };
                let text = message.map_or_else(
                    || {
                        if m.description.trim().is_empty() {
                            m.title.clone()
                        } else {
                            format!("{}\n\n{}", m.title, m.description.trim())
                        }
                    },
                    str::to_owned,
                );
                let c = merge::new_commit(
                    &tree,
                    std::slice::from_ref(t),
                    &author,
                    committer,
                    Some(&change_id),
                    &text,
                );
                merge::write_commit(r, &dir, &c).await.map_err(internal)
            }
            other => Err(ServiceError::invalid(
                "strategy",
                "invalid",
                format!("Unknown strategy {other}."),
            )),
        }
    }

    /// Rebases `commits` (bottom first, no merges) onto `onto` with the
    /// merge engine: headers, authors, and change IDs survive, signatures
    /// go (recorded in `signatures`). Returns the new commit of each, in
    /// order. A commit of a change that already landed whose patch the
    /// target has (so it would be empty) is left out: its entry is the
    /// commit below it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn rebase_commits(
        &self,
        m: &MergeRequest,
        dir: &std::path::Path,
        commits: &[slath_git::browse::LogEntry],
        onto: &ObjectId,
        committer: &str,
        ids: &HashMap<String, String>,
        signatures: &mut Vec<(String, String)>,
    ) -> Result<Vec<ObjectId>> {
        let r = &self.runner;
        let landed = self.landed_commits(m).await?;
        let mut reader = slath_git::ObjectReader::open(r, dir)
            .await
            .map_err(internal)?;
        let mut onto = onto.clone();
        let mut out = Vec::with_capacity(commits.len());
        for c in commits {
            let raw = reader.read_raw_commit(&c.oid).await.map_err(internal)?;
            let tree = match merge::merge_trees(r, dir, c.parents.first(), &onto, &c.oid)
                .await
                .map_err(internal)?
            {
                TreeMerge::Clean(tree) => tree,
                TreeMerge::Conflicts(files) => {
                    return Err(conflicts::merge_conflicts(
                        format!(
                            "Merging into {} conflicts in: {}.",
                            m.target_branch,
                            files.join(", ")
                        ),
                        &files,
                    ));
                }
            };
            if landed.contains(c.oid.as_str()) {
                let below = reader.read_raw_commit(&onto).await.map_err(internal)?;
                if below.tree() == Some(tree.as_str().as_bytes()) {
                    out.push(onto.clone());
                    continue;
                }
            }
            let new = merge::rewrite(
                &raw,
                &tree,
                std::slice::from_ref(&onto),
                committer,
                ids.get(c.oid.as_str()).map(String::as_str),
            );
            onto = merge::write_commit(r, dir, &new).await.map_err(internal)?;
            if raw.header(b"gpgsig").is_some() || raw.header(b"gpgsig-sha256").is_some() {
                signatures.push((c.oid.as_str().to_owned(), onto.as_str().to_owned()));
            }
            out.push(onto.clone());
        }
        Ok(out)
    }

    /// The current revision's commits whose change already landed.
    async fn landed_commits(&self, m: &MergeRequest) -> Result<std::collections::HashSet<String>> {
        let merged: std::collections::HashSet<uuid::Uuid> =
            slath_db::mr_changes::changes(&self.pool, m.id)
                .await?
                .into_iter()
                .filter(|c| c.state == "merged")
                .map(|c| c.id)
                .collect();
        Ok(slath_db::mr_changes::versions(&self.pool, m.id)
            .await?
            .into_iter()
            .filter(|v| v.revision_seq == m.revisions)
            .filter(|v| v.change_id.is_some_and(|k| merged.contains(&k)))
            .map(|v| v.commit_oid)
            .collect())
    }

    /// Deletes the source branch after a merge, if the merger can push it
    /// and it isn't protected from deletion. A fork's branch is its owner's
    /// and stays. Failures only cost the delete.
    async fn delete_source(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &MergeRequest,
        head: &ObjectId,
    ) {
        if m.source_repo_id != Some(a.repo.id) || !a.can(subject, Action::RepoPush) {
            return;
        }
        let Some(branch) = m.source_ref.strip_prefix(b"refs/heads/") else {
            return;
        };
        if let Ok(rules) = slath_db::protections::list(&self.pool, a.repo.id).await
            && crate::protections::effective(&rules, branch).block_deletion
        {
            return;
        }
        let Ok(name) = RefName::parse(m.source_ref.clone()) else {
            return;
        };
        let dir = self.repo_path(a.repo.id);
        if let Err(e) =
            slath_git::refs::update_cas(&self.runner, &dir, &name, None, Some(head)).await
        {
            tracing::info!(error = %e, "the source branch wasn't deleted after the merge");
            return;
        }
        let user = match subject {
            Subject::User { id, .. } => Some(*id),
            _ => None,
        };
        let zero = "0".repeat(40);
        if let Err(e) = self
            .record_push(
                a.repo.id,
                user,
                slath_db::refs::Cause::Vouched,
                &[slath_git::ipc::RefUpdate {
                    name: m.source_ref.clone(),
                    old: head.as_str().to_owned(),
                    new: zero,
                }],
            )
            .await
        {
            tracing::warn!(error = %e, "recording the deleted source branch failed");
        }
    }
}
