// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A person's checkout, for commands that run in it: which branch it's on,
//! which files a push would change, and a copy of its files as a commit.
//! Nothing in it is written.

mod snapshot;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::browse::{HeadCommit, files_in, head_commit, merge_base, resolve_commit};
use crate::error::GitError;
use crate::object::{Blob, ObjectId, ObjectReader};
use crate::runner::{Invocation, Output, Runner};

pub use snapshot::Snapshot;

/// What the default branch is called where the server hasn't said it.
const USUAL: [&str; 3] = ["main", "master", "trunk"];

/// How many branches are compared with the files that are here.
const MAX_COMPARED: usize = 20;

#[derive(Debug)]
pub struct Checkout<'a> {
    runner: &'a Runner,
    /// The top directory of its files.
    pub root: PathBuf,
    git_dir: PathBuf,
    /// Which files the person ignores in all repositories. It's the only
    /// setting of theirs that counts, beside those of the checkout.
    ignored: Option<String>,
}

/// A branch as the server had it when the checkout last heard of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// What the checkout calls it, such as `origin/main`.
    pub name: String,
    /// What the server calls it.
    pub branch: String,
    pub commit: ObjectId,
}

impl<'a> Checkout<'a> {
    /// The checkout that a directory belongs to, if it's in one.
    pub async fn find(runner: &'a Runner, directory: &Path) -> Result<Option<Self>, GitError> {
        let asked = runner.global().arg("-C").arg(directory).args([
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
        ]);
        let out = asked.output().await?;
        if !out.status.success() {
            let is_none = String::from_utf8_lossy(&out.stderr).contains("not a git repository");
            return if is_none { Ok(None) } else { Err(failed(out)) };
        }
        let mut lines = out.stdout.trim_ascii_end().split(|&b| b == b'\n');
        let mut path = || {
            lines
                .next()
                .map(|line| PathBuf::from(OsStr::from_bytes(line)))
        };
        let (Some(root), Some(git_dir)) = (path(), path()) else {
            return Err(GitError::Protocol("no paths of the checkout"));
        };
        let mut checkout = Self {
            runner,
            root,
            git_dir,
            ignored: None,
        };
        checkout.ignored = checkout.ignored_everywhere().await?;
        Ok(Some(checkout))
    }

    /// Where the person's settings name a file with patterns, unless those
    /// of the checkout do. Git itself finds one in the usual place.
    async fn ignored_everywhere(&self) -> Result<Option<String>, GitError> {
        let ask = ["--path", "--get", "core.excludesFile"];
        let here = self.git(&["config"]).args(ask).output().await?;
        if here.status.success() {
            return Ok(None);
        }
        for name in [".gitconfig", ".config/git/config"] {
            let file = self.runner.config().home_dir.join(name);
            if !file.is_file() {
                continue;
            }
            let named = self
                .runner
                .global()
                .args(["config", "--includes", "--file"]);
            let named = lines(&named.arg(&file).args(ask).output().await?).pop();
            if named.is_some() {
                return Ok(named);
            }
        }
        Ok(None)
    }

    /// The branch it's on; none if that isn't clear.
    pub async fn branch(&self) -> Result<Option<String>, GitError> {
        let head = self.git(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
        let head = head.output().await?;
        if head.status.success() {
            return Ok(lines(&head).pop());
        }
        match resolve_commit(self.runner, &self.git_dir, b"HEAD").await? {
            Some(head) => self.branch_around(&head).await,
            None => Ok(None),
        }
    }

    /// The branch of a checkout that has only a commit. In one of jj that's
    /// the commit below the one that people work on, so the branch may also
    /// be directly above it, with exactly the files that are here.
    async fn branch_around(&self, head: &ObjectId) -> Result<Option<String>, GitError> {
        let format = "--format=%(refname:lstrip=2) %(objectname) %(parent)";
        let branches = self.git(&["for-each-ref", format, "refs/heads/"]);
        let (mut here, mut above) = (Vec::new(), Vec::new());
        for line in lines(&branches.run().await?) {
            let mut parts = line.split(' ');
            let (Some(name), Some(commit)) = (parts.next(), parts.next()) else {
                continue;
            };
            if commit == head.as_str() {
                here.push(name.to_owned());
            } else if parts.any(|parent| parent == head.as_str()) {
                above.push((name.to_owned(), commit.to_owned()));
            }
        }
        if !above.is_empty() {
            here.clear();
        }
        if above.len() <= MAX_COMPARED {
            for (name, commit) in above {
                let commit = ObjectId::parse(commit.as_bytes()).map_err(GitError::Protocol)?;
                if self.changed_since(&commit).await?.is_empty() {
                    here.push(name);
                }
            }
        }
        Ok(here.pop().filter(|_| here.is_empty()))
    }

    /// The branch with this name on the server that it's pushed to.
    pub async fn on_server(&self, branch: &str) -> Result<Option<Known>, GitError> {
        match self.remote(branch).await? {
            Some(remote) => self.known(&remote, branch).await,
            None => Ok(None),
        }
    }

    /// The default branch of the server that a branch is pushed to.
    pub async fn default_branch(&self, branch: &str) -> Result<Option<Known>, GitError> {
        let Some(remote) = self.remote(branch).await? else {
            return Ok(None);
        };
        let within = format!("refs/remotes/{remote}/");
        let head = self.git(&["symbolic-ref", "--quiet"]);
        let head = head.arg(format!("{within}HEAD")).output().await?;
        let head = lines(&head).pop();
        let named = head.as_deref().and_then(|head| head.strip_prefix(&within));
        for name in named.into_iter().chain(USUAL) {
            if let Some(known) = self.known(&remote, name).await? {
                return Ok(Some(known));
            }
        }
        Ok(None)
    }

    /// Where a branch is pushed to: the name of the remote, and its address
    /// as the checkout's settings have it.
    pub async fn origin(&self, branch: &str) -> Result<Option<(String, String)>, GitError> {
        let Some(remote) = self.remote(branch).await? else {
            return Ok(None);
        };
        let url = self.git(&["remote", "get-url", "--push", &remote]);
        let url = lines(&url.output().await?).into_iter().next();
        Ok(Some((remote, url.unwrap_or_default())))
    }

    /// What a commit says about itself.
    pub async fn about(&self, commit: &ObjectId) -> Result<Option<HeadCommit>, GitError> {
        head_commit(self.runner, &self.git_dir, commit).await
    }

    /// The commit that a person names; none if there's no such commit.
    pub async fn commit(&self, name: &str) -> Result<Option<ObjectId>, GitError> {
        resolve_commit(self.runner, &self.git_dir, name.as_bytes()).await
    }

    /// The files directly in some directories, as they are in a commit, by
    /// path. Of one larger than `limit` bytes there's no content.
    pub async fn files_at(
        &self,
        commit: &ObjectId,
        directories: &[&str],
        limit: usize,
    ) -> Result<BTreeMap<String, Option<Vec<u8>>>, GitError> {
        let mut reader = ObjectReader::open(self.runner, &self.git_dir).await?;
        let mut files = BTreeMap::new();
        for directory in directories {
            for (path, blob) in files_in(&mut reader, commit, directory).await? {
                let content = match reader.read_blob(&blob, limit).await? {
                    Blob::Data(data) => Some(data),
                    Blob::TooLarge { .. } => None,
                };
                files.insert(path, content);
            }
        }
        Ok(files)
    }

    /// Where the checkout's history left that of `other`.
    pub async fn left(&self, other: &ObjectId) -> Result<Option<ObjectId>, GitError> {
        match resolve_commit(self.runner, &self.git_dir, b"HEAD").await? {
            Some(head) => merge_base(self.runner, &self.git_dir, other, &head).await,
            None => Ok(None),
        }
    }

    /// The files that differ from a commit, with what isn't committed, and
    /// new ones unless they're ignored. Of a renamed file it's both names.
    pub async fn changed_since(&self, commit: &ObjectId) -> Result<Vec<String>, GitError> {
        let diff = self.git(&["diff", "--no-ext-diff", "--no-renames", "--name-only", "-z"]);
        let diff = diff.args(["--end-of-options", commit.as_str(), "--"]);
        let new = self.git(&["ls-files", "--others", "--exclude-standard", "-z"]);
        let (diff, new) = tokio::try_join!(diff.run(), new.run())?;
        let (mut files, new) = (paths(&diff), paths(&new));
        // What the commit has but the index doesn't is gone to Git, though
        // the file may be there.
        let is_there = files.intersection(&new).copied();
        let same = self.same_as_in(commit, is_there.collect()).await?;
        files.extend(new);
        let files = files.iter().filter(|path| !same.contains(*path));
        let text = |path: &&[u8]| String::from_utf8_lossy(path).into_owned();
        Ok(files.map(text).collect())
    }

    /// Those of the files whose content is that in the commit.
    async fn same_as_in<'p>(
        &self,
        commit: &ObjectId,
        mut paths: Vec<&'p [u8]>,
    ) -> Result<BTreeSet<&'p [u8]>, GitError> {
        // Git reads one path per line.
        paths.retain(|path| !path.contains(&b'\n'));
        if paths.is_empty() {
            return Ok(BTreeSet::new());
        }
        let ask = |before: &str| {
            let line = |path: &&[u8]| [before.as_bytes(), *path, b"\n"].concat();
            paths.iter().flat_map(line).collect::<Vec<u8>>()
        };
        let here = self.git(&["hash-object", "--stdin-paths"]).stdin(ask(""));
        let there = self.git(&["cat-file", "--batch-check=%(objectname)"]);
        let there = there.stdin(ask(&format!("{commit}:")));
        let (here, there) = tokio::try_join!(here.run(), there.run())?;
        let ids = lines(&here).into_iter().zip(lines(&there));
        let same = paths.into_iter().zip(ids);
        Ok(same
            .filter(|(_, (here, there))| here == there)
            .map(|(path, _)| path)
            .collect())
    }

    /// Where a branch is pushed to: what its settings say, else `origin`,
    /// else the only one there is.
    async fn remote(&self, branch: &str) -> Result<Option<String>, GitError> {
        let of_branch = self.git(&["for-each-ref", "--format=%(push:remotename)"]);
        let of_branch = of_branch.arg(format!("refs/heads/{branch}")).run();
        let all = self.git(&["remote"]).run();
        let (of_branch, all) = tokio::try_join!(of_branch, all)?;
        let mut all = lines(&all);
        let named = lines(&of_branch).into_iter().chain(["origin".to_owned()]);
        for name in named {
            if all.contains(&name) {
                return Ok(Some(name));
            }
        }
        Ok(all.pop().filter(|_| all.is_empty()))
    }

    async fn known(&self, remote: &str, branch: &str) -> Result<Option<Known>, GitError> {
        let name = format!("refs/remotes/{remote}/{branch}");
        let commit = resolve_commit(self.runner, &self.git_dir, name.as_bytes()).await?;
        Ok(commit.map(|commit| Known {
            name: format!("{remote}/{branch}"),
            branch: branch.to_owned(),
            commit,
        }))
    }

    /// A command in the top directory that takes no locks, so it's never
    /// in the way of what the person does at the same time.
    fn git(&self, args: &[&str]) -> Invocation {
        self.command().args(args)
    }

    /// The same without its arguments, for more settings before them.
    fn command(&self) -> Invocation {
        let mut command = self.runner.global().arg("-C").arg(&self.root);
        if let Some(path) = &self.ignored {
            command = command.config("core.excludesFile", path);
        }
        command.arg("--no-optional-locks")
    }
}

fn paths(out: &Output) -> BTreeSet<&[u8]> {
    let paths = out.stdout.split(|&b| b == 0);
    paths.filter(|path| !path.is_empty()).collect()
}

fn lines(out: &Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&out.stdout);
    let lines = text.lines().filter(|line| !line.is_empty());
    lines.map(str::to_owned).collect()
}

fn failed(out: Output) -> GitError {
    GitError::Failed {
        status: out.status,
        stderr: out.stderr,
    }
}
