// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where a local run keeps its files, and that nothing of it is left: one
//! that was killed is cleaned up after by the next.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use slath_runner_lib::engine::{self, Engine, Kind};
use slath_runner_lib::job::Way;
use tempfile::TempDir;

/// What a run's directory has beside the files of its jobs.
const LOCK: &str = "lock";
const ENGINE: &str = "engine";
const JOBS: &str = "jobs";

/// The directory of one run, gone with this.
#[derive(Debug)]
pub struct Space {
    directory: TempDir,
    all: PathBuf,
    /// As long as it's locked, the run goes on.
    _lock: File,
}

impl Space {
    /// Makes a directory for a run in the person's cache, after removing
    /// what runs have left that were killed.
    pub fn new() -> Result<Self, String> {
        let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
        let cache = cache.filter(|path| path.is_absolute()).or_else(|| {
            let home = std::env::home_dir()?;
            Some(home.join(".cache"))
        });
        let all = cache.ok_or("where is your cache directory? Set XDG_CACHE_HOME")?;
        let all = all.join("slath/ci");
        Self::within(all.clone()).map_err(|e| format!("{}: {e}", all.display()))
    }

    fn within(all: PathBuf) -> io::Result<Self> {
        let runs = all.join("runs");
        let mut private = fs::DirBuilder::new();
        private.recursive(true).mode(0o700).create(&runs)?;
        // Only one at a time may look, or it could take a new directory
        // for one that's left.
        let looks = File::create(all.join(LOCK))?;
        looks.lock()?;
        for entry in fs::read_dir(&runs)? {
            remove_if_over(&entry?.path());
        }
        let directory = tempfile::Builder::new().prefix("run-").tempdir_in(&runs)?;
        let lock = File::create(directory.path().join(LOCK))?;
        lock.lock()?;
        Ok(Self {
            directory,
            all,
            _lock: lock,
        })
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    /// What containers of this run are called after.
    pub fn id(&self) -> &str {
        name(self.path())
    }

    /// For jobs that run on this machine itself.
    pub fn jobs(&self) -> PathBuf {
        self.path().join(JOBS)
    }

    /// Caches are kept for each checkout.
    pub fn caches(&self, root: &Path) -> PathBuf {
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let short: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
        self.all.join("caches").join(short)
    }

    /// The engine for this run's containers. It's noted first, so that they
    /// can be found if this program is killed.
    pub fn engine(&self, kind: Option<Kind>) -> Result<Engine, String> {
        let (engine, _) = engine::find(kind, self.id())?;
        let name = engine.kind.to_string();
        fs::write(self.path().join(ENGINE), name).map_err(|e| e.to_string())?;
        Ok(engine)
    }
}

fn name(directory: &Path) -> &str {
    let name = directory.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

/// Removes what a run has left that was killed. If that fails, the next
/// one tries again.
fn remove_if_over(directory: &Path) {
    let lock = File::options().write(true).open(directory.join(LOCK));
    if let Ok(lock) = &lock
        && lock.try_lock().is_err()
    {
        return;
    }
    if let Err(e) = remove(directory) {
        tracing::warn!("what an earlier run has left can't be removed: {e}");
    }
}

fn remove(directory: &Path) -> Result<(), String> {
    let engine = fs::read_to_string(directory.join(ENGINE)).unwrap_or_default();
    let kind = [Kind::Podman, Kind::Docker];
    let kind = kind.into_iter().find(|kind| kind.to_string() == engine);
    if let Some(kind) = kind {
        let (engine, _) = engine::find(Some(kind), name(directory))?;
        engine.remove_leftovers().map_err(|e| e.to_string())?;
    }
    // A job may have taken away the right to change its files.
    Way::Host {
        directory: directory.join(JOBS),
        helper: PathBuf::new(),
    }
    .clean()?;
    match fs::remove_dir_all(directory) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn conf_ci_21_what_a_killed_run_leaves_is_removed_by_the_next() {
        let home = tempfile::tempdir().unwrap();
        let space = || Space::within(home.path().join("ci")).unwrap();
        let runs = || fs::read_dir(home.path().join("ci/runs")).unwrap().count();
        let first = space();
        let second = space();
        assert_ne!(first.id(), second.id());
        assert_eq!(runs(), 2, "one that goes on is left alone");
        let caches = first.caches(Path::new("/a"));
        assert_ne!(caches, first.caches(Path::new("/b")));

        // As if it had been killed: the lock is gone, but not the files.
        let Space {
            directory, _lock, ..
        } = first;
        let left = directory.keep();
        let of_job = left.join(JOBS).join("1/work");
        fs::create_dir_all(&of_job).unwrap();
        fs::write(of_job.join("file"), "x").unwrap();
        fs::set_permissions(&of_job, fs::Permissions::from_mode(0o500)).unwrap();
        drop(_lock);
        assert!(left.exists());
        let third = space();
        assert!(!left.exists());
        assert_eq!(runs(), 2);
        drop((second, third));
        assert_eq!(runs(), 0);
    }
}
