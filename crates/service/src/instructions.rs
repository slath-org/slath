// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agent instructions from the trusted branch: the files of the
//! `instructions` path class as they stand on the branch the work lands
//! on, never a merge request's own versions, so a merge request can't
//! rewrite what its agent is told.

use serde::Serialize;
use slath_core::authz::{Action, Subject};
use slath_git::args::RefName;
use slath_git::object::{Blob, ObjectReader};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

/// One instruction file as delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstructionFile {
    pub path: String,
    /// `100644`, `100755`, or `120000` (a symbolic link, whose content is
    /// its target).
    pub mode: String,
    pub blob: String,
    /// The file's text; `None` when `omitted` says why.
    pub content: Option<String>,
    /// `too_large` (past `limits.instructions_max_bytes`) or `not_text`.
    pub omitted: Option<&'static str>,
}

/// Commands that bring back a branch's instruction files in a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Restore {
    pub paths: Vec<String>,
    pub git: String,
    pub jj: String,
}

/// The instruction files of a branch's head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instructions {
    pub branch: String,
    /// The head they were read from; `None` while the branch has none.
    pub commit: Option<String>,
    pub files: Vec<InstructionFile>,
    /// Whether there were more than `limits.instructions_max_files`.
    pub files_cut: bool,
    /// For a merge request that changes instruction files.
    pub restore: Option<Restore>,
}

impl Services {
    /// The instruction files on `branch` (default: the default branch) of
    /// a repository the caller may read.
    pub async fn repo_instructions(
        &self,
        subject: &Subject,
        (ns, repo): (&str, &str),
        branch: Option<&str>,
    ) -> Result<Instructions> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let branch = branch.unwrap_or(&a.repo.default_branch).to_owned();
        if self.content_trust_hides_branch(subject, &branch).await? {
            return Err(ServiceError::NotFound);
        }
        let i = self.instructions_on(&a, &branch).await?;
        if i.commit.is_none() && branch != a.repo.default_branch {
            // A branch that isn't there, unlike an empty default branch.
            return Err(ServiceError::NotFound);
        }
        Ok(i)
    }

    /// The instruction files on a merge request's target branch, for
    /// whoever may read the merge request.
    pub async fn mr_instructions(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
    ) -> Result<Instructions> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        self.delivered_for_mr(&a, &m).await
    }

    /// [`Self::mr_instructions`] for a merge request already read.
    pub(crate) async fn delivered_for_mr(
        &self,
        a: &RepoAccess,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Instructions> {
        self.instructions_on(a, &m.target_branch).await
    }

    /// The instruction files on `branch`'s head, with the `instructions`
    /// class of the default branch, as everywhere.
    pub(crate) async fn instructions_on(
        &self,
        a: &RepoAccess,
        branch: &str,
    ) -> Result<Instructions> {
        let mut out = Instructions {
            branch: branch.to_owned(),
            commit: None,
            files: Vec::new(),
            files_cut: false,
            restore: None,
        };
        let Ok(name) = RefName::parse(format!("refs/heads/{branch}").as_bytes()) else {
            return Ok(out);
        };
        let dir = self.repo_path(a.repo.id);
        let Some(head) = slath_git::refs::read(&self.runner, &dir, &name)
            .await
            .map_err(ServiceError::internal)?
        else {
            return Ok(out);
        };
        out.commit = Some(head.as_str().to_owned());
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        let Some(class) = classes.get("instructions") else {
            return Ok(out);
        };
        let mut files: Vec<_> = slath_git::browse::tree_files(&self.runner, &dir, &head)
            .await
            .map_err(ServiceError::internal)?
            .into_iter()
            .filter(|f| class.matches(&f.path))
            .collect();
        files.sort_by(|x, y| x.path.cmp(&y.path));
        let max_files = self.config.limits.instructions_max_files;
        out.files_cut = files.len() > max_files;
        files.truncate(max_files);
        let mut budget =
            usize::try_from(self.config.limits.instructions_max_bytes.get()).unwrap_or(usize::MAX);
        let mut reader = ObjectReader::open(&self.runner, &dir)
            .await
            .map_err(ServiceError::internal)?;
        for f in files {
            let (content, omitted) = match reader
                .read_blob(&f.oid, budget)
                .await
                .map_err(ServiceError::internal)?
            {
                Blob::TooLarge { .. } => (None, Some("too_large")),
                Blob::Data(data) => match String::from_utf8(data) {
                    Ok(text) => {
                        budget -= text.len();
                        (Some(text), None)
                    }
                    Err(_) => (None, Some("not_text")),
                },
            };
            out.files.push(InstructionFile {
                path: String::from_utf8_lossy(&f.path).into_owned(),
                mode: f.mode,
                blob: f.oid.as_str().to_owned(),
                content,
                omitted,
            });
        }
        Ok(out)
    }
}
