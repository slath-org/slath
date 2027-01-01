// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What jobs take of the machine's storage. Few file systems have a limit
//! for a directory, so the runner looks now and then and ends a job that
//! takes too much.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::engine::{self, Engine, Limits};

pub const GIB: f64 = (1u64 << 30) as f64;

/// With less than this, the engine itself soon fails.
const RESERVE: u64 = 2 << 30;

/// How often it looks how much is free, which costs next to nothing.
const OFTEN: Duration = Duration::from_secs(1);
/// How often it asks how much a job has written.
const SOMETIMES: Duration = Duration::from_secs(5);
/// The engine looks at every file for that. If it takes long, the pause is
/// so many times as long, but not longer than this.
const TIMES: u32 = 20;
const LONGEST: Duration = Duration::from_secs(30);

/// Where the engine keeps its containers, or the runner its workspaces.
#[derive(Debug, Clone)]
pub struct Storage {
    pub path: PathBuf,
    pub reserve_bytes: u64,
}

impl Storage {
    pub fn new(path: PathBuf) -> Self {
        let reserve_bytes = RESERVE;
        Self {
            path,
            reserve_bytes,
        }
    }

    pub fn is_full(&self) -> bool {
        free(&self.path).is_some_and(|free| free < self.reserve_bytes)
    }
}

/// The free bytes at a path, or where it's going to be. Nothing if the
/// system can't tell.
pub fn free(path: &Path) -> Option<u64> {
    let there = path.ancestors().find(|path| path.exists())?;
    let disk = rustix::fs::statvfs(there).ok()?;
    (disk.f_blocks > 0).then(|| disk.f_bavail.saturating_mul(disk.f_frsize))
}

/// Watches a job until it's over. If it takes too much, its containers are
/// removed; returns why.
pub(crate) fn watch(
    (engine, limits, storage): (&Engine, &Limits, &Storage),
    task: &str,
    is_over: &AtomicBool,
) -> Option<String> {
    let mut next = Instant::now() + SOMETIMES;
    let why = loop {
        engine::pause(OFTEN, engine::soon(is_over)).ok()?;
        if storage.is_full() {
            break "this runner’s machine has almost no space left".to_owned();
        }
        if Instant::now() < next {
            continue;
        }
        let start = Instant::now();
        match engine.written(task, engine::soon(is_over)) {
            Ok(bytes) if bytes > limits.disk_bytes => {
                let most = limits.disk_bytes as f64 / GIB;
                break format!(
                    "the job has written more than {most:.1} GiB, the most that this runner \
                     allows (`container.disk_mib`)"
                );
            }
            Ok(_) | Err(engine::Error::Cancelled) => {}
            Err(e) => tracing::warn!(task, "can't tell how much the job has written: {e}"),
        }
        next = Instant::now() + (start.elapsed() * TIMES).clamp(SOMETIMES, LONGEST);
    };
    if is_over.load(Ordering::Relaxed) {
        return None;
    }
    if let Err(e) = engine.remove(task) {
        tracing::warn!(task, "can't stop the job's containers: {e}");
    }
    Some(why)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_when_a_disk_is_full() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::new(directory.path().join("not/yet/there"));
        assert!(free(&storage.path).unwrap() > 0);
        storage.reserve_bytes = 1;
        assert!(!storage.is_full());
        storage.reserve_bytes = u64::MAX;
        assert!(storage.is_full());
        // It has no blocks, so nobody can tell. Other systems don't have it.
        if cfg!(target_os = "linux") {
            storage.path = "/proc".into();
            assert!(!storage.is_full());
        }
    }
}
