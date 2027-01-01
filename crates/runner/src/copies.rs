// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Copies of repositories on the runner's machine, so that a job fetches
//! only what's new.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use slath_runner_protocol::Trust;

use crate::checkout::{Of, Request, text};
use crate::engine::{self, Until};
use crate::git::{Error, Git, Run, remove};

/// How long a copy stays that no job uses.
const UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl Git {
    /// Fetches what's new into this machine's copy, and from there what the
    /// job needs. Returns whether it did: without a copy, or if something is
    /// wrong with it, the server has everything.
    pub(crate) fn fetch_through_copy(
        &self,
        run: &Run<'_>,
        of: Of<'_>,
        (request, commit, name): (&Request, &str, Option<&str>),
        url: &str,
        tree: &Path,
    ) -> Result<bool, Error> {
        let id = text(of.github, "repository_id");
        // Only of the run's own repository: the server isn't asked again
        // whether a job may read what's in a copy already.
        if !self.keeps_copies || !request.is_own || id.is_empty() {
            return Ok(false);
        }
        // Jobs with outside code have other copies than trusted ones.
        let whose = match of.trust {
            Trust::Trusted => "trusted",
            Trust::External => "external",
        };
        // By its ID: another repository could get the same address later.
        let copy = hash(&format!("{url} {id} {}", commit.len()));
        let copy = self.directory.join("copies").join(whose).join(copy);
        let Some(path) = copy.to_str() else {
            return Ok(false);
        };
        std::fs::create_dir_all(&copy)?;
        // Whoever gets here second waits, and then has less to fetch.
        let _lock = lock(&copy.with_extension("lock"), run.until)?;
        let update = || {
            if !copy.join("HEAD").exists() {
                if let Err(e) = self.remove_unused() {
                    tracing::warn!("unused copies can't be removed: {e}");
                }
                let format = if commit.len() == 64 { "sha256" } else { "sha1" };
                let format = format!("--object-format={format}");
                run.git(&copy, &["init", "--quiet", "--bare", &format])?;
            }
            let mut refs = request.refs(commit, name, "refs/heads");
            // So that it stays. Not by its name, since `a` and `a/b` can't
            // both be there but can come after each other.
            let kept = hash(name.unwrap_or_default());
            refs[0] = format!("+{commit}:refs/kept/{kept}");
            run.fetch(&copy, url, None, &refs)
        };
        match update() {
            Err(Error::Said(why)) => {
                tracing::warn!("a copy of {url} can't be updated: {why}");
                return Ok(false);
            }
            done => done?,
        }
        let fetched = if request.depth == Some(1) && !request.has_tags {
            pack(run, &copy, tree, commit, name)
        } else {
            let refs = request.refs(commit, name, "refs/remotes/origin");
            run.fetch(tree, path, request.depth, &refs)
        };
        match fetched {
            Err(Error::Said(why)) => {
                tracing::warn!("a copy of {url} is broken, so it's removed: {why}");
                remove(&copy)?;
                Ok(false)
            }
            done => done.map(|()| true),
        }
    }

    /// Removes copies that no job has used for long, so that they don't fill
    /// the disk one after the other.
    fn remove_unused(&self) -> std::io::Result<()> {
        for whose in ["trusted", "external"] {
            let Ok(entries) = std::fs::read_dir(self.directory.join("copies").join(whose)) else {
                continue;
            };
            for entry in entries {
                let path = entry?.path();
                if path.extension().is_none_or(|kind| kind != "lock") {
                    continue;
                }
                // Each use writes to it.
                let used = path.metadata()?.modified()?;
                if used.elapsed().is_ok_and(|time| time > UNUSED) {
                    let copy = path.with_extension("");
                    tracing::info!("removing the copy {}, which is unused", copy.display());
                    remove(&copy)?;
                    std::fs::remove_file(path)?;
                }
            }
        }
        Ok(())
    }
}

/// The same as fetching one commit from a copy, but much faster: that
/// would compute the hash of every file again.
fn pack(
    run: &Run<'_>,
    copy: &Path,
    tree: &Path,
    commit: &str,
    name: Option<&str>,
) -> Result<(), Error> {
    let mut wanted = format!("--shallow {commit}\n{commit}\n");
    let mut tag = None;
    if let Some(name) = name.filter(|name| name.starts_with("refs/tags/")) {
        let object = run.git(copy, &["rev-parse", "--verify", name])?;
        let _ = writeln!(wanted, "{object}");
        tag = Some((name, object));
    }
    let git = tree.join(".git");
    let packs = git.join("objects/pack");
    std::fs::create_dir_all(&packs)?;
    let to = packs.join("pack").display().to_string();
    let mut arguments = vec!["pack-objects", "--revs", "--shallow", "--quiet"];
    arguments.extend(["--delta-base-offset", &to]);
    run.git_with(copy, &arguments, wanted.as_bytes())?;
    std::fs::write(git.join("shallow"), format!("{commit}\n"))?;
    if let Some((name, object)) = tag {
        run.git(tree, &["update-ref", name, &object])?;
    }
    Ok(())
}

/// Waits until no other job fetches into the same copy.
fn lock(path: &Path, until: Until<'_>) -> Result<std::fs::File, Error> {
    let file = std::fs::File::create(path)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            Err(std::fs::TryLockError::WouldBlock) => {}
        }
        if until.cancelled.load(Ordering::Relaxed) {
            return Err(engine::Error::Cancelled.into());
        }
        if Instant::now() >= until.deadline {
            return Err(engine::Error::TooLong("waiting for another checkout".to_owned()).into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn hash(text: &str) -> String {
    let mut hash = String::new();
    for byte in Sha256::digest(text).iter().take(16) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}
