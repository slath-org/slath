// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agent instructions from the trusted branch: the files of the
//! `instructions` path class as they stand on the branch the work lands
//! on, never a merge request's own versions, so a merge request can't
//! rewrite what its agent is told. A work order's own branches aren't
//! trusted either: for a merge request stacked on one, they come from the
//! first branch down the stack outside the orders' branches (or the
//! default branch), so an agent can't write its own next instructions.
//! When a work order's task token reads
//! them, the order records which blobs it got (that they were delivered,
//! not that the agent followed them).

use serde::Serialize;
use slath_core::authz::{Action, Credential, Subject};
use slath_core::work_scope::shell_quote;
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

/// What a path class's description asks of its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassDescription {
    pub name: String,
    pub description: String,
    /// Whether the text has a hidden character.
    pub hidden_characters: bool,
}

/// The descriptions of the path classes the work touches, from the
/// default branch's `.slath/paths.toml` like the classes themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassDescriptions {
    /// The default branch's head they were read from; `None` while it
    /// has none.
    pub commit: Option<String>,
    /// Sorted by name; only classes with a description.
    pub classes: Vec<ClassDescription>,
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
    /// What the repository says about the classes the work touches.
    pub path_classes: ClassDescriptions,
}

/// How far down a stack of work-order branches delivery looks.
const STACK_MAX: usize = 50;

/// The order number of a work order's branch, `wo/<n>/…`.
fn order_number(branch: &str) -> Option<i32> {
    let rest = branch.strip_prefix("wo/")?;
    let (n, tail) = rest.split_once('/')?;
    if tail.is_empty() || n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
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
        // An order's task token gets what its paths may touch; anyone
        // else, the whole repository's.
        let scope = self.delivery_scope(subject, &a, None).await?;
        let mut i = self.instructions_on(&a, &branch, scope.as_deref()).await?;
        if i.commit.is_none() && branch != a.repo.default_branch {
            // A branch that isn't there, unlike an empty default branch.
            return Err(ServiceError::NotFound);
        }
        i.path_classes = self
            .class_descriptions(&a, |c| scope.as_ref().is_none_or(|s| c.may_meet(s)))
            .await?;
        self.record_delivery(subject, &i).await?;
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
        self.delivered_for_mr(subject, &a, &m).await
    }

    /// [`Self::mr_instructions`] for a merge request already read.
    pub(crate) async fn delivered_for_mr(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Instructions> {
        let branch = self.trusted_branch(a, &m.target_branch).await?;
        let scope = self.delivery_scope(subject, a, Some(m)).await?;
        let mut i = self.instructions_on(a, &branch, scope.as_deref()).await?;
        let changed = self.mr_changed_paths(m).await?;
        if let Some(commit) = &i.commit {
            let paths = self.changed_instructions(a, &changed).await;
            if !paths.is_empty() {
                i.restore = Some(restore(commit, paths));
            }
        }
        i.path_classes = self
            .class_descriptions(a, |c| changed.iter().any(|p| c.matches(p)))
            .await?;
        self.record_delivery(subject, &i).await?;
        Ok(i)
    }

    /// The instruction files a merge request's current revision changes
    /// (a rename: both paths), against its merge base.
    pub async fn mr_changed_instructions(
        &self,
        a: &RepoAccess,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Vec<String>> {
        let changed = self.mr_changed_paths(m).await?;
        Ok(self.changed_instructions(a, &changed).await)
    }

    /// Those of `changed` that are instruction files.
    async fn changed_instructions(&self, a: &RepoAccess, changed: &[Vec<u8>]) -> Vec<String> {
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        let Some(class) = classes.get("instructions") else {
            return Vec::new();
        };
        changed
            .iter()
            .filter(|p| class.matches(p))
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect()
    }

    /// The descriptions of the default branch's path classes that
    /// `touched` picks, labeled with its head.
    async fn class_descriptions(
        &self,
        a: &RepoAccess,
        touched: impl Fn(&slath_core::path_classes::Class) -> bool,
    ) -> Result<ClassDescriptions> {
        let mut out = ClassDescriptions {
            commit: None,
            classes: Vec::new(),
        };
        let Ok(name) = RefName::parse(format!("refs/heads/{}", a.repo.default_branch).as_bytes())
        else {
            return Ok(out);
        };
        let dir = self.repo_path(a.repo.id);
        let Some(head) = slath_git::refs::read(&self.runner, &dir, &name)
            .await
            .map_err(ServiceError::internal)?
        else {
            return Ok(out);
        };
        // The file from the commit that labels it.
        let blob = self
            .blob_at(a.repo.id, head.as_str(), slath_core::path_classes::FILE)
            .await;
        let text = blob.as_deref().map(String::from_utf8_lossy);
        let classes = slath_core::path_classes::PathClasses::parse(text.as_deref());
        out.commit = Some(head.as_str().to_owned());
        out.classes = classes
            .classes()
            .iter()
            .filter(|c| touched(c))
            .filter_map(|c| {
                let d = c.description.as_ref()?;
                Some(ClassDescription {
                    name: c.name.clone(),
                    description: d.clone(),
                    hidden_characters: slath_core::hidden_chars::any(d),
                })
            })
            .collect();
        Ok(out)
    }

    /// The path scope that narrows delivered instructions: that of the
    /// merge request's order when it has one, else that of the task
    /// token's order in this repository; `None` when neither has a scope.
    async fn delivery_scope(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        m: Option<&slath_db::merge_requests::MergeRequest>,
    ) -> Result<Option<Vec<String>>> {
        if let Some(m) = m
            && let Some(o) = self.order_of_mr(m).await?
            && let Some((paths, _)) = self.order_paths(&o).await?
        {
            return Ok(Some(paths));
        }
        let Subject::User {
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return Ok(None);
        };
        match slath_db::work_orders::get_by_id(&self.pool, *order_id).await? {
            Some(o) if o.repo_id == a.repo.id => Ok(self.order_paths(&o).await?.map(|(p, _)| p)),
            _ => Ok(None),
        }
    }

    /// The branch whose instructions a merge request into `target` gets.
    /// A work order's branch (`wo/<n>/…` of an order of the repository) was
    /// written by its agent, so it's followed down the stack: to the target
    /// of the open merge request from it, until a branch outside every
    /// order's; the default branch when the stack ends on an order's branch
    /// or is longer than [`STACK_MAX`].
    pub(crate) async fn trusted_branch(&self, a: &RepoAccess, target: &str) -> Result<String> {
        let mut branch = target.to_owned();
        for _ in 0..STACK_MAX {
            let Some(n) = order_number(&branch) else {
                return Ok(branch);
            };
            if slath_db::work_orders::get(&self.pool, a.repo.id, n)
                .await?
                .is_none()
            {
                return Ok(branch);
            }
            let below = slath_db::merge_requests::open_by_source(
                &self.pool,
                a.repo.id,
                format!("refs/heads/{branch}").as_bytes(),
            )
            .await?
            .into_iter()
            .find(|(_, repo, _)| *repo == a.repo.id);
            let Some((id, _, _)) = below else { break };
            let Some(next) = slath_db::merge_requests::get_by_id(&self.pool, id).await? else {
                break;
            };
            branch = next.target_branch;
        }
        Ok(a.repo.default_branch.clone())
    }

    /// The instruction files on `branch`'s head, with the `instructions`
    /// class of the default branch, as everywhere. With a path `scope`,
    /// only those on the way to it, from the root down; otherwise all,
    /// sorted by path.
    pub(crate) async fn instructions_on(
        &self,
        a: &RepoAccess,
        branch: &str,
        scope: Option<&[String]>,
    ) -> Result<Instructions> {
        let mut out = Instructions {
            branch: branch.to_owned(),
            commit: None,
            files: Vec::new(),
            files_cut: false,
            restore: None,
            path_classes: ClassDescriptions {
                commit: None,
                classes: Vec::new(),
            },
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
        if let Some(scope) = scope {
            let names: Vec<String> = files
                .iter()
                .map(|f| String::from_utf8_lossy(&f.path).into_owned())
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let order = slath_core::work_scope::scoped_instructions(&refs, scope);
            let mut by_name: std::collections::HashMap<&str, _> =
                refs.iter().copied().zip(files).collect();
            files = order.iter().filter_map(|p| by_name.remove(p)).collect();
        }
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

    /// Records, for a task token, which instruction blobs its order got,
    /// unless the order's last delivery from that branch had the same
    /// files.
    async fn record_delivery(&self, subject: &Subject, i: &Instructions) -> Result<()> {
        let Subject::User {
            credential: Credential::Task { order_id, .. },
            ..
        } = subject
        else {
            return Ok(());
        };
        let Some(commit) = &i.commit else {
            return Ok(());
        };
        let files: Vec<_> = i
            .files
            .iter()
            .map(|f| serde_json::json!({"path": f.path, "blob": f.blob}))
            .collect();
        let detail = serde_json::json!({"branch": i.branch, "commit": commit, "files": files});
        let last = slath_db::work_orders::last_delivery(&self.pool, *order_id, &i.branch).await?;
        let same = last
            .as_ref()
            .is_some_and(|l| l.get("files") == detail.get("files"));
        if !same {
            slath_db::work_orders::insert_delivery(&self.pool, *order_id, commit, &detail).await?;
        }
        Ok(())
    }
}

/// Commands that bring back `commit`'s versions of `paths` in a working
/// copy, deleting those `commit` doesn't have. jj takes each path as an
/// exact file from the workspace root.
fn restore(commit: &str, paths: Vec<String>) -> Restore {
    let git: Vec<String> = paths.iter().map(|p| shell_quote(p)).collect();
    let jj: Vec<String> = paths
        .iter()
        .map(|p| {
            let escaped = p.replace('\\', "\\\\").replace('"', "\\\"");
            shell_quote(&format!("root-file:\"{escaped}\""))
        })
        .collect();
    Restore {
        git: format!(
            "git restore --source={commit} --worktree -- {}",
            git.join(" ")
        ),
        jj: format!("jj restore --from {commit} {}", jj.join(" ")),
        paths,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_branches_are_wo_number_slash_name() {
        assert_eq!(order_number("wo/3/fix"), Some(3));
        assert_eq!(order_number("wo/12/a/b"), Some(12));
        for b in [
            "wo/3", "wo/3/", "wo/x/fix", "wo//fix", "main", "wo-3/fix", "wo/+3/x",
        ] {
            assert_eq!(order_number(b), None, "{b}");
        }
    }

    #[test]
    fn restore_commands_quote_paths_for_the_shell_and_jj() {
        let r = restore(
            "abc123",
            vec![
                "AGENTS.md".into(),
                ".cursor/rules/it's here.mdc".into(),
                "a\"b.md".into(),
            ],
        );
        assert_eq!(
            r.git,
            "git restore --source=abc123 --worktree -- AGENTS.md '.cursor/rules/it'\\''s here.mdc' 'a\"b.md'"
        );
        assert_eq!(
            r.jj,
            "jj restore --from abc123 'root-file:\"AGENTS.md\"' 'root-file:\".cursor/rules/it'\\''s here.mdc\"' 'root-file:\"a\\\"b.md\"'"
        );
        assert_eq!(r.paths.len(), 3);
    }
}
