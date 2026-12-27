// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Some files of one commit on top of another, without a checkout: what a
//! change's tests say without the change.

use std::path::Path;

use crate::browse::ChangedFile;
use crate::error::GitError;
use crate::object::ObjectId;
use crate::runner::Runner;

/// The tree of `commit` with `files` as they are in another commit of the
/// repository. A renamed one leaves its old place, a deleted one stays, and
/// whatever is in the way of a file makes room. `index` is the path of a
/// file for the time of this call; there mustn't be one yet.
pub async fn with_files(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    files: &[ChangedFile],
    index: &Path,
) -> Result<ObjectId, GitError> {
    let made = write_tree(runner, git_dir, commit, files, index).await;
    if let Err(e) = tokio::fs::remove_file(index).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "removing a temporary index failed");
    }
    made
}

async fn write_tree(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    files: &[ChangedFile],
    index: &Path,
) -> Result<ObjectId, GitError> {
    // Only the directories that change are written as new trees, since the
    // index knows the others.
    let here = || runner.repo(git_dir).index(index);
    here().args(["read-tree", commit.as_str()]).run().await?;
    let mut entries = Vec::new();
    let mut set = |mode: &str, oid: &str, path: &[u8]| {
        entries.extend_from_slice(format!("{mode} {oid}\t").as_bytes());
        entries.extend_from_slice(path);
        entries.push(0);
    };
    // First what goes: a file may have moved into a directory that's named
    // like its old place.
    let none = "0".repeat(commit.as_str().len());
    for from in files.iter().filter_map(|file| file.renamed_from.as_ref()) {
        set("0", &none, from);
    }
    for file in files.iter().filter(|file| !file.is_deleted()) {
        set(&file.mode, &file.oid, &file.path);
    }
    let update = here().args(["update-index", "--replace", "-z", "--index-info"]);
    update.stdin(entries).run().await?;
    let written = here().arg("write-tree").run().await?;
    ObjectId::parse(written.stdout.trim_ascii())
        .map_err(|_| GitError::Protocol("write-tree output"))
}
