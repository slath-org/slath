// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Undoing what landed: a merge request of its own, with a branch that Slath
//! makes, and with all requirements of the target.

use slath_core::authz::{Action, Subject};
use slath_core::ids::UserId;
use slath_db::merge_requests::MergeRequest;
use slath_db::mr_landings::Landing;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::browse::changed_files;
use slath_git::ipc::RefUpdate;
use slath_git::merge::{TreeMerge, merge_trees, new_commit, write_commit};
use slath_git::refs::{RefUpdateError, read, update_cas};

use crate::accountable::person;
use crate::error::{Result, ServiceError};
use crate::merge_requests::NewMr;
use crate::repos::RepoAccess;
use crate::update_branch::SourceWrite;
use crate::{Services, conflicts};

/// How many branches of one merge request's reverts can exist at a time.
const MOST_BRANCHES: usize = 20;

fn internal(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::internal(e.to_string())
}

impl Services {
    /// Opens a merge request that undoes a landing of `number`: for people
    /// who can push a branch.
    pub async fn revert_landing(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        landing: i32,
    ) -> Result<MergeRequest> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let me = person(subject)?;
        self.authorize(subject, &a, Action::RepoPush)?;
        self.authorize(subject, &a, Action::MrCreate)?;
        self.require_confirmed(subject).await?;
        let landings = self.landings(&m).await?;
        let landing = landings.iter().find(|of| of.number == landing);
        let landing = landing.ok_or(ServiceError::NotFound)?;
        let (target, commit) = self.write_revert(subject, (&a, &m), landing).await?;
        let branch = self
            .revert_branch(subject, (&a, &m), me, (&target, &commit))
            .await?;
        let new = NewMr {
            source_branch: branch,
            target_branch: landing.target_branch.clone(),
            title: format!("Revert: {}", m.title).chars().take(200).collect(),
            description: format!(
                "This undoes what !{number} brought to `{}` in {}.",
                landing.target_branch, landing.after
            ),
            ..NewMr::default()
        };
        self.create_mr(subject, ns, repo, &new).await
    }

    /// The target's head, and a commit on it without what landed.
    async fn write_revert(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        landing: &Landing,
    ) -> Result<(ObjectId, ObjectId)> {
        let parse = |oid: &str| ObjectId::parse(oid).map_err(internal);
        let (before, after) = (parse(&landing.before)?, parse(&landing.after)?);
        let dir = self.repo_path(a.repo.id);
        let target = RefName::branch(landing.target_branch.as_bytes()).map_err(internal)?;
        let head = read(&self.runner, &dir, &target).await.map_err(internal)?;
        let gone = || ServiceError::conflict(format!("{} is gone.", landing.target_branch));
        let head = head.ok_or_else(gone)?;
        // From what landed back to what was there before, on today's target.
        let tree = merge_trees(&self.runner, &dir, Some(&after), &head, &before);
        let tree = match tree.await.map_err(internal)? {
            TreeMerge::Clean(tree) => tree,
            TreeMerge::Conflicts(files) => {
                let why = format!(
                    "Later changes to {} touch the same lines. Undo it in a clone.",
                    landing.target_branch
                );
                return Err(conflicts::merge_conflicts(why, &files));
            }
        };
        let who = self.identity(subject).await?;
        let message = format!(
            "Revert \"{}\"\n\nThis undoes what !{} brought to {} in\n{}.",
            m.title, m.number, landing.target_branch, landing.after
        );
        self.scan_message(a, m, "revert", Some(&message)).await?;
        let commit = new_commit(
            &tree,
            std::slice::from_ref(&head),
            &who,
            &who,
            None,
            &message,
        );
        let commit = write_commit(&self.runner, &dir, &commit).await;
        let commit = commit.map_err(internal)?;
        let undone = changed_files(&self.runner, &dir, Some(&head), &commit).await;
        if undone.map_err(internal)?.is_empty() {
            return Err(ServiceError::conflict(format!(
                "Nothing of it is left on {}.",
                landing.target_branch
            )));
        }
        Ok((head, commit))
    }

    /// Makes the first free branch of `revert-7`, `revert-7-2`, …, as a push
    /// by the same person could.
    async fn revert_branch(
        &self,
        subject: &Subject,
        (a, m): (&RepoAccess, &MergeRequest),
        me: UserId,
        (target, commit): (&ObjectId, &ObjectId),
    ) -> Result<String> {
        let dir = self.repo_path(a.repo.id);
        for nth in 1..=MOST_BRANCHES {
            let branch = match nth {
                1 => format!("revert-{}", m.number),
                _ => format!("revert-{}-{nth}", m.number),
            };
            let write = SourceWrite {
                src: a.repo.id,
                role: a.ctx.role,
                maintainer_edit: false,
                source: RefName::branch(branch.as_bytes()).map_err(internal)?,
                head: target.clone(),
            };
            if let Some(why) = self
                .source_protection_refusal(subject, &write, false)
                .await?
            {
                return Err(ServiceError::conflict(format!(
                    "Slath can't make the branch {branch}: {why}."
                )));
            }
            match update_cas(&self.runner, &dir, &write.source, Some(commit), None).await {
                Ok(()) => {}
                Err(RefUpdateError::Conflict { .. }) => continue,
                Err(e) => return Err(internal(e)),
            }
            let update = RefUpdate {
                name: write.source.as_bytes().to_vec(),
                old: "0".repeat(commit.as_str().len()),
                new: commit.as_str().to_owned(),
            };
            let cause = slath_db::refs::Cause::Relayed;
            self.record_push(a.repo.id, Some(me), cause, &[update])
                .await?;
            return Ok(branch);
        }
        Err(ServiceError::conflict(format!(
            "There are {MOST_BRANCHES} branches of reverts of !{} already. Delete those you don't need.",
            m.number
        )))
    }
}
