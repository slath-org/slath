// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Removes the directories of jobs that ran on this machine, whatever they
//! have done to them.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::engine::unshare;

pub fn remove_or_warn(directory: &Path) {
    if let Err(e) = remove(directory) {
        tracing::warn!(
            "can't remove what a job has left in {}: {e}. If it made files as another user, \
             for example with Docker, remove the directory as root",
            directory.display()
        );
    }
}

/// Removes a directory if it's there, also one in which a job has taken
/// away the right to change something, as some tools do.
fn remove(directory: &Path) -> io::Result<()> {
    let missing = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    match std::fs::remove_dir_all(directory) {
        Err(e) if missing(&e) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let removed = make_writable(directory);
            let removed = removed.and_then(|()| std::fs::remove_dir_all(directory));
            removed.or_else(|e| remove_with_podman(directory).ok_or(e))
        }
        result => result,
    }
}

fn make_writable(directory: &Path) -> io::Result<()> {
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        // Not through a link: that could lead out of the directory.
        if entry.file_type()?.is_dir() {
            make_writable(&entry.path())?;
        }
    }
    Ok(())
}

/// Podman without root privileges gives files to other IDs that belong to the
/// same user, and it can act as all of them. It also keeps what it has
/// mounted for containers, even if they were killed. Only it sees these
/// mounts, and they can lead out of the directory. So nothing is removed
/// while one is left.
fn remove_with_podman(directory: &Path) -> Option<()> {
    let directory = directory.canonicalize().ok()?;
    let mounts = || {
        Some(mounts_below(
            &unshare(&["cat", "/proc/self/mountinfo"])?,
            &directory,
        ))
    };
    for place in mounts()? {
        unshare(&["umount".as_ref(), "-l".as_ref(), place.as_os_str()]);
    }
    if !mounts()?.is_empty() {
        return None;
    }
    unshare(&["rm".as_ref(), "-rf".as_ref(), directory.as_os_str()])?;
    (!directory.exists()).then_some(())
}

/// The places in a directory where something is mounted, with the newest
/// first, as it can be on top of others.
fn mounts_below(mounts: &str, directory: &Path) -> Vec<PathBuf> {
    let places = mounts.lines().filter_map(|line| line.split(' ').nth(4));
    let places = places.map(|place| {
        // The kernel writes these as numbers, and the backslash, too.
        let place = place.replace("\\040", " ").replace("\\011", "\t");
        PathBuf::from(place.replace("\\012", "\n").replace("\\134", "\\"))
    });
    let mut places: Vec<_> = places
        .filter(|place| place.starts_with(directory))
        .collect();
    places.reverse();
    places
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_04_a_directory_without_rights_is_removed() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("kept"), "").unwrap();
        let directory = tempfile::tempdir().unwrap().keep();
        let inner = directory.join("a/b");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("c"), "").unwrap();
        std::os::unix::fs::symlink(outside.path(), directory.join("a/link")).unwrap();
        for path in [&inner, &directory.join("a")] {
            let locked = std::fs::Permissions::from_mode(0o500);
            std::fs::set_permissions(path, locked).unwrap();
        }
        remove(&directory).unwrap();
        assert!(!directory.exists() && outside.path().join("kept").exists());
        remove(&directory).unwrap();
    }

    #[test]
    fn mounts_in_a_directory_are_found() {
        let mounts = "28 1 0:25 / / rw shared:1 - btrfs /dev/a rw\n\
            30 28 0:25 /x /jobs/1/a\\040b rw - btrfs /dev/a rw\n\
            31 30 0:30 / /jobs/1/a\\040b/c\\134040 rw - tmpfs none rw\n\
            32 28 0:31 / /jobs/10 rw - tmpfs none rw\n";
        let found = mounts_below(mounts, Path::new("/jobs/1"));
        assert_eq!(
            found,
            ["/jobs/1/a b/c\\040", "/jobs/1/a b"].map(PathBuf::from)
        );
    }
}
