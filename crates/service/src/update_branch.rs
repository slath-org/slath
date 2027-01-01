// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Updating a merge request's branch with its target on the server: rebase
//! it onto the target (with the merge engine, so headers, authors, and
//! change IDs survive) or merge the target into it. Whoever may push to the
//! source branch may do it, and so may target writers on a fork merge
//! request that allows edits by maintainers. The source's branch protection
//! applies as it would to a push, and the branch moves only by
//! compare-and-swap. The new head becomes a revision right away.

use slath_core::authz::{Action, RepoState, Subject};
use slath_db::merge_requests::MergeRequest;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::merge::{self, TreeMerge};
use slath_git::refs::RefUpdateError;

use crate::Services;
use crate::conflicts;
use crate::error::{Result, ServiceError};

/// A checked write of a merge request's source branch.
pub(crate) struct SourceWrite {
    pub src: slath_core::ids::RepoId,
    /// The writer's role on the source repository (for its protection).
    pub role: Option<slath_core::authz::Role>,
    /// Allowed as an edit by a maintainer of the target (audited as such).
    pub maintainer_edit: bool,
    pub source: RefName,
    /// The head the write starts from.
    pub head: ObjectId,
}

fn internal(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::internal(e.to_string())
}

impl Services {
    /// Whether the subject may update the merge request's source branch:
    /// `Some((access to the source, by edits of maintainers))`, or `None`.
    async fn branch_update_right(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
    ) -> Result<Option<(Option<crate::repos::RepoAccess>, bool)>> {
        let Some(src) = m.source_repo_id else {
            return Ok(None);
        };
        if !matches!(subject, Subject::User { .. }) {
            return Ok(None);
        }
        let src_access = match self.repo_access_by_id(subject, src, Action::RepoRead).await {
            Ok(s) => Some(s),
            Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => None,
            Err(e) => return Err(e),
        };
        if src_access
            .as_ref()
            .is_some_and(|s| s.can(subject, Action::RepoPush))
        {
            return Ok(Some((src_access, false)));
        }
        let edit = src != a.repo.id
            && self
                .maintainer_edit_grants(subject, src)
                .await?
                .iter()
                .any(|(r, id)| *id == m.id && *r == m.source_ref);
        Ok(edit.then_some((src_access, true)))
    }

    /// Whether the subject may write the merge request's source branch on
    /// the server (update it, apply suggestions to it): never in an
    /// archived repository. Checked before anything else about the merge
    /// request is revealed.
    pub(crate) async fn may_write_source(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
    ) -> Result<bool> {
        Ok(a.repo.state != RepoState::Archived
            && self.branch_update_right(subject, a, m).await?.is_some())
    }

    /// Whether the subject may update the branch (the merge box offers it).
    pub async fn may_update_branch(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
    ) -> bool {
        m.state == "open"
            && self
                .branch_update_right(subject, a, m)
                .await
                .is_ok_and(|r| r.is_some())
    }

    /// Brings the source branch up to date with the target, by `rebase` or
    /// `merge`. `expected_head_oid`, if given, must be the current head.
    pub async fn update_mr_branch(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        method: &str,
        expected_head_oid: Option<&str>,
    ) -> Result<MergeRequest> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let Subject::User { id: user, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        // Who may update it comes first: nobody else learns anything about
        // the merge request's state or head from the answer.
        if !subject.token_allows(Action::MrUpdateBranch.scope())
            || !self.may_write_source(subject, &a, &m).await?
        {
            return Err(a.refusal());
        }
        if !matches!(method, "rebase" | "merge") {
            return Err(ServiceError::invalid(
                "method",
                "invalid",
                "Choose rebase or merge.",
            ));
        }
        if m.state != "open" {
            return Err(conflicts::not_open(&m));
        }
        let head = m.head_oid.as_deref().ok_or_else(conflicts::no_revision)?;
        if let Some(e) = expected_head_oid.filter(|e| *e != head) {
            return Err(conflicts::head_moved(&m, e));
        }
        let head = ObjectId::parse(head).map_err(internal)?;
        let w = self.source_write(subject, &a, &m, &head).await?;
        let dir = self.repo_path(a.repo.id);
        let target =
            RefName::branch(m.target_branch.as_bytes()).map_err(|_| internal("bad target"))?;
        let t = slath_git::refs::read(&self.runner, &dir, &target)
            .await
            .map_err(internal)?
            .ok_or_else(|| ServiceError::conflict("The target branch doesn’t exist.".into()))?;
        if merge::is_ancestor(&self.runner, &dir, &t, &head)
            .await
            .map_err(internal)?
        {
            return Err(ServiceError::conflict(format!(
                "The branch is already up to date with {}.",
                m.target_branch
            )));
        }
        if let Some(why) = self
            .source_protection_refusal(subject, &w, method == "rebase")
            .await?
        {
            let why = if method == "rebase" && why.contains("force pushes") {
                format!("{why}, which a rebase is; merge instead")
            } else {
                why.to_owned()
            };
            return Err(ServiceError::conflict(format!(
                "The branch can’t be updated: {why}."
            )));
        }
        let committer = self.identity(subject).await?;
        let new = if method == "rebase" {
            let ids = self.change_ids(&m).await?;
            let mut signatures = Vec::new();
            self.build(
                &a,
                &m,
                ("rebase", &t, &head),
                &committer,
                &ids,
                None,
                &mut signatures,
            )
            .await?
        } else {
            let tree = match merge::merge_trees(&self.runner, &dir, None, &head, &t)
                .await
                .map_err(internal)?
            {
                TreeMerge::Clean(tree) => tree,
                TreeMerge::Conflicts(files) => {
                    return Err(conflicts::merge_conflicts(
                        format!(
                            "Merging {} into the branch conflicts in: {}.",
                            m.target_branch,
                            files.join(", ")
                        ),
                        &files,
                    ));
                }
            };
            let text = format!(
                "Merge branch '{}' into {}",
                m.target_branch,
                m.source_branch()
            );
            let c = merge::new_commit(
                &tree,
                &[head.clone(), t.clone()],
                &committer,
                &committer,
                None,
                &text,
            );
            merge::write_commit(&self.runner, &dir, &c)
                .await
                .map_err(internal)?
        };
        self.move_source(&w, &a, &m, &new, *user).await?;
        slath_db::issues::insert_event(
            &self.pool,
            a.repo.id,
            "merge_request",
            *m.id.as_uuid(),
            Some(*user),
            "branch_updated",
            &serde_json::json!({"method": method, "target": m.target_branch, "from": head.as_str(), "to": new.as_str()}),
        )
        .await?;
        self.audit(
            subject,
            if w.maintainer_edit {
                "push.maintainer_edit"
            } else {
                "mr.update_branch"
            },
            crate::audit::Target::new("merge_request", Some(*m.id.as_uuid()))
                .in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({"number": m.number, "method": method, "oid": new.as_str()}),
        )
        .await;
        slath_db::merge_requests::get_by_id(&self.pool, m.id)
            .await?
            .ok_or(ServiceError::NotFound)
    }

    /// Who may write the merge request's source branch, and its state:
    /// checks the right (push on the source, or edits by maintainers), that
    /// the source repository isn't archived, and that the branch is still
    /// at `head` (the current revision).
    pub(crate) async fn source_write(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
        head: &ObjectId,
    ) -> Result<SourceWrite> {
        let src = m
            .source_repo_id
            .ok_or_else(|| ServiceError::conflict("The source repository is gone.".into()))?;
        let Some((src_access, maintainer_edit)) = self.branch_update_right(subject, a, m).await?
        else {
            return Err(a.refusal());
        };
        if src_access
            .as_ref()
            .is_some_and(|s| s.repo.state == RepoState::Archived)
        {
            return Err(ServiceError::conflict(
                "The source repository is archived.".into(),
            ));
        }
        let source = RefName::parse(m.source_ref.clone()).map_err(|_| internal("bad source"))?;
        if slath_git::refs::read(&self.runner, &self.repo_path(src), &source)
            .await
            .map_err(internal)?
            .as_ref()
            != Some(head)
        {
            return Err(ServiceError::conflict(
                "The source branch moved since the last revision; wait for it to show up and try again."
                    .into(),
            ));
        }
        Ok(SourceWrite {
            src,
            role: src_access.and_then(|s| s.ctx.role),
            maintainer_edit,
            source,
            head: head.clone(),
        })
    }

    /// Why the source's branch protection refuses this write (as it would a
    /// push by the same person), if it does. `force`: the new head doesn't
    /// contain the old one.
    pub(crate) async fn source_protection_refusal(
        &self,
        subject: &Subject,
        w: &SourceWrite,
        force: bool,
    ) -> Result<Option<&'static str>> {
        let branch = w
            .source
            .as_bytes()
            .strip_prefix(b"refs/heads/")
            .unwrap_or(w.source.as_bytes());
        let rules = slath_db::protections::list(&self.pool, w.src).await?;
        let p = crate::protections::effective(&rules, branch);
        if !p.protected {
            return Ok(None);
        }
        Ok(if p.denies_bot(subject) {
            Some("its branch protection doesn’t list this bot")
        } else if force && p.block_force_push {
            Some("its branch protection doesn’t allow force pushes")
        } else if p.nobody || p.require_mr {
            Some("its branch protection only allows changes through merge requests")
        } else if p
            .push_role
            .is_some_and(|min| w.role.is_none_or(|r| r < min))
        {
            Some("its branch protection needs a higher role to push")
        } else {
            None
        })
    }

    /// Moves the source branch from the checked head to `new` (built in the
    /// target repository) by compare-and-swap; a fork receives exactly the
    /// new commits through a temporary ref. Records the push and the new
    /// revision.
    pub(crate) async fn move_source(
        &self,
        w: &SourceWrite,
        a: &crate::repos::RepoAccess,
        m: &MergeRequest,
        new: &ObjectId,
        user: slath_core::ids::UserId,
    ) -> Result<()> {
        let src_dir = self.repo_path(w.src);
        let dir = self.repo_path(a.repo.id);
        // Before anything points at them: the commits Slath wrote.
        self.record_written_for_bot(a.repo.id, &dir, new, user)
            .await;
        let tmp = (w.src != a.repo.id).then(slath_git::refs::sync_temp);
        if let Some(tmp) = &tmp {
            slath_git::forks::fetch_commit(&self.runner, &src_dir, &dir, new, tmp)
                .await
                .map_err(internal)?;
        }
        let moved = slath_git::refs::update_cas(
            &self.runner,
            &src_dir,
            &w.source,
            Some(new),
            Some(&w.head),
        )
        .await;
        if let Some(tmp) = &tmp {
            let _ = slath_git::refs::update_cas(&self.runner, &src_dir, tmp, None, Some(new)).await;
        }
        match moved {
            Ok(()) => {}
            Err(RefUpdateError::Conflict { .. }) => {
                return Err(conflicts::ref_moved(
                    &String::from_utf8_lossy(&m.source_ref),
                    "The source branch moved meanwhile; try again.",
                ));
            }
            Err(e) => return Err(internal(e)),
        }
        // From here on, the branch has moved, whatever happens to the rest.
        // The reconciler finds a push that wasn't recorded, and the push's
        // job makes the revision if it's missing.
        let push = self
            .record_push(
                w.src,
                Some(user),
                slath_db::refs::Cause::Relayed,
                &[slath_git::ipc::RefUpdate {
                    name: m.source_ref.clone(),
                    old: w.head.as_str().to_owned(),
                    new: new.as_str().to_owned(),
                }],
            )
            .await;
        if let Err(e) = push {
            tracing::error!(error = %e, repo = %w.src, "recording a push failed");
        }
        if let Err(e) = self.sync_mr(m.id, Some(user)).await {
            tracing::warn!(error = %e, mr = %m.id, "recording a revision failed for now");
        }
        Ok(())
    }

    /// Records the commits Slath wrote for a bot that end at `new`, which
    /// no ref of `dir` reaches yet, as written for it. Failures are
    /// logged: attribution never blocks a write.
    async fn record_written_for_bot(
        &self,
        repo: slath_core::ids::RepoId,
        dir: &std::path::Path,
        new: &ObjectId,
        user: slath_core::ids::UserId,
    ) {
        let r = async {
            let bot = slath_db::users::get(&self.pool, user)
                .await?
                .is_some_and(|u| u.kind == slath_core::authz::UserKind::Bot);
            if !bot {
                return Ok::<_, ServiceError>(());
            }
            let commits =
                slath_git::scan::new_commits(&self.runner, dir, None, std::slice::from_ref(new))
                    .await
                    .map_err(internal)?;
            let oids: Vec<String> = commits.iter().map(|c| c.as_str().to_owned()).collect();
            if !oids.is_empty() {
                let how = slath_db::bot_commits::Arrival {
                    order: None,
                    written_by_slath: true,
                };
                slath_db::bot_commits::insert(&self.pool, repo, user, &oids, how).await?;
            }
            Ok(())
        };
        if let Err(e) = r.await {
            tracing::warn!(error = %e, %repo, "recording the commits Slath wrote for a bot failed");
        }
    }
}
