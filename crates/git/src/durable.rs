// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What Git's own settings don't sync to disk. Git syncs the contents of
//! objects and refs before it renames them into place (see the runner),
//! but not the directories, so a power cut could still undo the rename of
//! a ref after Slath confirmed a push. It never syncs `HEAD` or a new
//! repository's config either.
//!
//! On ext4, XFS, and btrfs, syncing a directory also keeps every rename
//! that came before it, so the objects a ref needs need no more than this.
//!
//! Nothing here fails its caller: by then the change is made and visible.
//! A failure is logged; it means that the disk has a problem.

use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::args::RefName;

/// Syncs the directories in which updating `names` renamed files.
pub async fn sync_refs(git_dir: &Path, names: impl IntoIterator<Item = &RefName>) {
    let mut dirs = BTreeSet::from([git_dir.to_path_buf(), git_dir.join("reftable")]);
    for name in names {
        dirs.extend(ref_dirs(git_dir, name));
    }
    run(git_dir, move || {
        // The deepest first: a directory's own name is in its parent.
        dirs.iter().rev().try_for_each(|d| sync(d))
    })
    .await;
}

/// Syncs `HEAD` after it was pointed at another branch.
pub async fn sync_head(git_dir: &Path) {
    let dir = git_dir.to_path_buf();
    run(git_dir, move || {
        sync(&dir.join("HEAD")).and_then(|()| sync(&dir))
    })
    .await;
}

/// Syncs a repository made in one go: every directory, and every file
/// except objects, which Git synced when it wrote them.
pub async fn sync_repo(git_dir: &Path) {
    let dir = git_dir.to_path_buf();
    run(git_dir, move || sync_tree(&dir, false)).await;
}

/// Syncs the directory that `path` was just renamed into, and the one
/// above, which may be new, too.
pub async fn sync_name(path: &Path) {
    let dirs: Vec<PathBuf> = path.ancestors().skip(1).take(2).map(Into::into).collect();
    run(path, move || dirs.iter().try_for_each(|d| sync(d))).await;
}

/// Syncs the whole file system that holds `dir`, after writing very many
/// files (a restore).
pub fn sync_file_system(dir: &Path) -> io::Result<()> {
    rustix::fs::syncfs(File::open(dir)?).map_err(Into::into)
}

/// The directories from the one that holds `name` up to `refs`.
fn ref_dirs(git_dir: &Path, name: &RefName) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let file = git_dir.join(std::ffi::OsStr::from_bytes(name.as_bytes()));
    file.ancestors()
        .skip(1)
        .take_while(|d| *d != git_dir)
        .map(Into::into)
        .collect()
}

/// Git removes directories that a deleted ref leaves empty, and only some
/// repositories have a `reftable` directory.
fn sync(path: &Path) -> io::Result<()> {
    match File::open(path) {
        Ok(f) => f.sync_all(),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn sync_tree(dir: &Path, objects: bool) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            sync_tree(&entry.path(), objects || entry.file_name() == "objects")?;
        } else if kind.is_file() && !objects {
            sync(&entry.path())?;
        }
    }
    sync(dir)
}

async fn run(what: &Path, f: impl FnOnce() -> io::Result<()> + Send + 'static) {
    let done = tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e)));
    if let Err(e) = done {
        tracing::error!(error = %e, path = %what.display(), "syncing to disk failed; a power cut could undo the last change");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_directories_of_a_ref_end_at_refs() {
        let name = RefName::parse(b"refs/heads/a/b".to_vec()).unwrap();
        let dirs = ref_dirs(Path::new("/r.git"), &name);
        assert_eq!(
            dirs,
            ["/r.git/refs/heads/a", "/r.git/refs/heads", "/r.git/refs"].map(PathBuf::from)
        );
    }

    #[test]
    fn what_is_gone_needs_no_sync_and_other_failures_show() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("objects/ab")).unwrap();
        std::fs::write(dir.path().join("HEAD"), "x").unwrap();
        sync(&dir.path().join("refs/heads/gone")).unwrap();
        sync(&dir.path().join("HEAD/below-a-file")).unwrap();
        sync_tree(dir.path(), false).unwrap();
        sync_file_system(dir.path()).unwrap();
        assert!(sync_tree(&dir.path().join("gone"), false).is_err());
    }
}
