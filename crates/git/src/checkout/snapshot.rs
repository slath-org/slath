// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The files of a checkout as a commit, with what isn't committed, for jobs
//! that run on the person's own machine. It's in a repository of its own,
//! which borrows the objects that there are already: in that of the person,
//! neither the index, the refs, nor the objects change.

use std::io;
use std::path::{Path, PathBuf};

use super::{Checkout, failed, lines};
use crate::browse::resolve_commit;
use crate::error::GitError;
use crate::object::ObjectId;
use crate::runner::{Invocation, Output};

/// The commit that a checkout's files make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The commit below the files; none if there's none yet.
    pub head: Option<ObjectId>,
    /// `head` itself if everything is committed.
    pub commit: ObjectId,
}

impl Checkout<'_> {
    /// Makes a bare repository in `directory`, which mustn't exist, with a
    /// commit of all files that aren't ignored. It's at `full_ref`. The
    /// branches that the server had when the checkout last heard of it are
    /// there, too, and the tags.
    pub async fn snapshot(
        &self,
        directory: &Path,
        full_ref: &str,
        remote: Option<&str>,
    ) -> Result<Snapshot, GitError> {
        let asked = self.git(&[
            "rev-parse",
            "--path-format=absolute",
            "--show-object-format",
        ]);
        let asked = asked.args(["--git-path", "objects", "--git-path", "index"]);
        let asked = lines(&asked.args(["--git-path", "shallow"]).run().await?);
        let [format, objects, index, shallow] = asked.as_slice() else {
            return Err(GitError::Protocol("no paths of the repository"));
        };
        let init = self.runner.global().args(["init", "--quiet", "--bare"]);
        let init = init.arg(format!("--object-format={format}"));
        init.arg(directory).run().await?;
        let own_objects = directory.join("objects");
        std::fs::write(own_objects.join("info/alternates"), alternate(objects)?)?;
        // With it, only the files that have changed are read.
        let own_index = directory.join("index");
        copy_if_there(Path::new(index), &own_index)?;
        copy_if_there(Path::new(shallow), &directory.join("shallow"))?;

        let here = || quick(self.command()).writing_to(&own_index, &own_objects);
        here().args(["add", "--all", "--", ":/"]).run().await?;
        let tree = one_id(&here().arg("write-tree").run().await?)?;
        let head = resolve_commit(self.runner, &self.git_dir, b"HEAD").await?;
        let commit = match &head {
            Some(head) if self.tree_of(head).await? == tree => head.clone(),
            _ => {
                let mut commit = here()
                    .config("user.name", "Working tree")
                    .config("user.email", "working-tree@localhost")
                    .args(["commit-tree", "-m", "What's in the working tree"]);
                if let Some(head) = &head {
                    commit = commit.args(["-p", head.as_str()]);
                }
                one_id(&commit.arg(tree.as_str()).run().await?)?
            }
        };
        self.copy_refs(directory, remote, full_ref, &commit).await?;
        Ok(Snapshot { head, commit })
    }

    async fn tree_of(&self, commit: &ObjectId) -> Result<ObjectId, GitError> {
        let tree = format!("{commit}^{{tree}}");
        let tree = self.git(&["rev-parse", "--verify", "--end-of-options", &tree]);
        one_id(&tree.run().await?)
    }

    async fn copy_refs(
        &self,
        directory: &Path,
        remote: Option<&str>,
        full_ref: &str,
        commit: &ObjectId,
    ) -> Result<(), GitError> {
        let of_remote = remote.map(|remote| format!("refs/remotes/{remote}/"));
        let all = self.git(&[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/tags/",
        ]);
        let all = lines(&all.args(&of_remote).run().await?);
        let mut orders = format!("create {full_ref} {commit}\n");
        for line in &all {
            let Some((id, name)) = line.split_once(' ') else {
                continue;
            };
            let branch = of_remote
                .as_ref()
                .and_then(|start| name.strip_prefix(start));
            let name = match branch {
                Some("HEAD") => continue,
                Some(branch) => format!("refs/heads/{branch}"),
                None => name.to_owned(),
            };
            // A name can't be a directory of others at the same time.
            let is_within = |a: &str, b: &str| {
                let rest = a.strip_prefix(b);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            if !is_within(&name, full_ref) && !is_within(full_ref, &name) {
                orders.push_str(&format!("create {name} {id}\n"));
            }
        }
        let update = quick(self.runner.repo(directory)).args(["update-ref", "--stdin"]);
        let out = update.stdin(orders.into_bytes()).output().await?;
        if out.status.success() {
            Ok(())
        } else {
            Err(failed(out))
        }
    }
}

/// It's gone soon, so it doesn't have to survive a power cut.
fn quick(command: Invocation) -> Invocation {
    command.config("core.fsync", "none")
}

fn one_id(out: &Output) -> Result<ObjectId, GitError> {
    ObjectId::parse(out.stdout.trim_ascii_end()).map_err(GitError::Protocol)
}

/// A line of the file that names where other objects are.
fn alternate(objects: &str) -> Result<String, GitError> {
    if objects.contains('\n') {
        return Err(GitError::Protocol(
            "a line break in the path of the repository",
        ));
    }
    // Git reads it like a string in C if it starts with a quote.
    Ok(format!("{objects}\n"))
}

fn copy_if_there(from: &Path, to: &PathBuf) -> io::Result<()> {
    match std::fs::copy(from, to) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
