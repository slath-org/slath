// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `actions/cache`, `actions/cache/restore`, and `actions/cache/save`, which
//! are parts of the runner. A job can always do without a cache, so what
//! goes wrong with one is a warning in its log.

use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};
use slath_runner_protocol::{Cache, Find, MAX_RESTORE_KEYS, Save, problem_with_key};

use crate::artifacts::{Mover, files, input, is_on, size};
use crate::pack::Order;
use crate::place::Ended;
use crate::state::Pairs;
use crate::steps::Stopped;

/// How long to wait for the server. Then it's faster to do without.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);

/// Changes when archives of another version can't be read anymore.
const FORMAT: &str = "1";

/// What a step wants to have kept, and under which name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wish {
    key: String,
    /// What else has to be the same for an entry to fit.
    version: String,
    patterns: String,
}

/// What came of it.
pub(crate) struct Restored {
    pub outputs: Pairs,
    pub line: String,
    /// Whether there's an entry with exactly this key.
    pub is_exact: bool,
}

/// One where the same paths mean the same files. The directory of the job
/// doesn't matter, since archives don't have it either.
fn version(system: &str, root: &str, patterns: &str) -> String {
    let mut hash = Sha256::new();
    for part in [FORMAT, system] {
        hash.update(part);
        hash.update("\n");
    }
    for line in patterns.lines().filter(|line| !line.is_empty()) {
        let (not, path) = match line.strip_prefix('!') {
            Some(path) => ("!", path.trim_start()),
            None => ("", line),
        };
        let path = match path.strip_prefix(root) {
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ if path.starts_with('/') => path.to_owned(),
            _ => format!("~/work/{path}"),
        };
        hash.update(format!("{not}{}\n", path.trim_end_matches('/')));
    }
    let hash = hash.finalize();
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Makes a warning of what went wrong, but not of the end of the step.
fn or_warning(e: Stopped) -> Result<String, Stopped> {
    match e {
        Stopped::Step(Ended::NotStarted(why)) => Ok(format!(
            "##[warning]The job goes on without the cache: {why}"
        )),
        other => Err(other),
    }
}

impl Mover<'_> {
    /// Reads what a step says. `system` is the one that the files are for.
    pub fn wish(&self, with: &Pairs, system: &str) -> Result<Wish, Stopped> {
        let key = input(with, "key").unwrap_or_default();
        if let Some(why) = problem_with_key(key) {
            return Err(Stopped::why(why));
        }
        let patterns = input(with, "path");
        let patterns = patterns.ok_or_else(|| Stopped::why("It needs a `path`."))?;
        let patterns = self.without_home(patterns);
        Ok(Wish {
            key: key.to_owned(),
            version: version(system, self.root, &patterns),
            patterns,
        })
    }

    /// Fetches the best entry for what a step wants.
    pub fn restore(&self, wish: &Wish, with: &Pairs) -> Result<Restored, Stopped> {
        let is_required = is_on(with, "fail-on-cache-miss")?;
        let only_looks = is_on(with, "lookup-only")?;
        let others = input(with, "restore-keys").unwrap_or_default().lines();
        let others = others.map(str::trim).filter(|name| !name.is_empty());
        let restore_keys: Vec<String> = others.map(str::to_owned).collect();
        if restore_keys.len() > MAX_RESTORE_KEYS {
            let why = format!("There can be at most {MAX_RESTORE_KEYS} `restore-keys`.");
            return Err(Stopped::why(why));
        }
        if let Some(why) = restore_keys.iter().find_map(|name| problem_with_key(name)) {
            return Err(Stopped::why(format!("`restore-keys`: {why}")));
        }
        let find = Find {
            key: wish.key.clone(),
            restore_keys,
            version: wish.version.clone(),
        };
        let (found, line) = match self.fetch_best(&find, only_looks) {
            Ok(Some((cache, line))) => (Some(cache), line),
            Ok(None) => (None, format!("There's no cache for `{}` yet.", wish.key)),
            Err(e) => (None, or_warning(e)?),
        };
        if found.is_none() && is_required {
            let why = line.strip_prefix("##[warning]").unwrap_or(&line);
            return Err(Stopped::why(why));
        }
        let is_exact = found.as_ref().map(|cache| cache.key == wish.key);
        let outputs = [
            ("cache-primary-key", wish.key.clone()),
            // As on GitHub: nothing if there was none at all.
            (
                "cache-hit",
                is_exact.map_or_else(String::new, |is| is.to_string()),
            ),
            (
                "cache-matched-key",
                found.map(|cache| cache.key).unwrap_or_default(),
            ),
        ];
        Ok(Restored {
            outputs: outputs.map(|(name, value)| (name.to_owned(), value)).into(),
            line,
            is_exact: is_exact == Some(true),
        })
    }

    fn fetch_best(
        &self,
        find: &Find,
        only_looks: bool,
    ) -> Result<Option<(Cache, String)>, Stopped> {
        let start = Instant::now();
        let found = self.retry(|| Ok(self.server.find_cache(self.task, find)?))?;
        let Some(cache) = found else { return Ok(None) };
        if only_looks {
            let line = format!("There's a cache `{}`: {}", cache.key, size(cache.size));
            return Ok(Some((cache, line)));
        }
        let archive = self.archive();
        self.receive(&archive, &cache.sha256, || {
            self.server.cache(self.task, &cache.id)
        })?;
        let unpacked = self.order(&Order::UnpackCache {
            archive: archive.clone(),
            root: self.root.to_owned(),
        });
        // The steps may need the room.
        self.place.write(&archive, b"")?;
        let line = format!(
            "Restored `{}`: {}, {}, in {:.1} s",
            cache.key,
            files(unpacked?.count),
            size(cache.size),
            start.elapsed().as_secs_f64()
        );
        Ok(Some((cache, line)))
    }

    /// Saves what a step wants, unless there's an entry like it. Returns a
    /// line for the log.
    pub fn save(&self, wish: &Wish) -> Result<String, Stopped> {
        self.try_to_save(wish).or_else(or_warning)
    }

    fn try_to_save(&self, wish: &Wish) -> Result<String, Stopped> {
        let start = Instant::now();
        let find = Find {
            key: wish.key.clone(),
            restore_keys: Vec::new(),
            version: wish.version.clone(),
        };
        let known = format!("There's a cache `{}` already.", wish.key);
        // Another job may have been faster, and packing takes a while.
        let found = self.retry(|| Ok(self.server.find_cache(self.task, &find)?))?;
        if found.is_some_and(|cache| cache.key == wish.key) {
            return Ok(known);
        }
        let archive = self.archive();
        let packed = self.order(&Order::PackCache {
            root: self.root.to_owned(),
            patterns: wish.patterns.clone(),
            archive: archive.clone(),
        })?;
        if packed.path.is_empty() {
            return Err(Stopped::why("there are no files at its `path`."));
        }
        let save = Save {
            key: wish.key.clone(),
            version: wish.version.clone(),
            sha256: packed.sha256.clone(),
        };
        let saved = self.send(&packed, |content| {
            self.server
                .save_cache(self.task, &save, packed.size, content)
        });
        self.place.write(&archive, b"")?;
        if !saved? {
            return Ok(known);
        }
        Ok(format!(
            "Saved `{}`: {}, {}, in {:.1} s",
            wish.key,
            files(packed.count),
            size(packed.size),
            start.elapsed().as_secs_f64()
        ))
    }

    fn archive(&self) -> String {
        format!("{}/temp/cache.tar.zst", self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_10_an_entry_fits_where_paths_mean_the_same() {
        let one = version("Linux-X64", "/slath", "/slath/home/.npm\ntarget");
        for (system, root, patterns, expected) in [
            // The job can be elsewhere.
            (
                "Linux-X64",
                "/jobs/7",
                "/jobs/7/home/.npm\n/jobs/7/work/target",
                true,
            ),
            ("Linux-X64", "/slath", "/slath/home/.npm/\n\ntarget/", true),
            ("Linux-ARM64", "/slath", "/slath/home/.npm\ntarget", false),
            ("Linux-X64", "/slath", "/slath/home/.npm\n!target", false),
            ("Linux-X64", "/slath", "/slath/home/.npm\n/target", false),
            ("Linux-X64", "/sla", "/slath/home/.npm\ntarget", false),
        ] {
            let other = version(system, root, patterns);
            assert_eq!(other == one, expected, "{system} {root} {patterns}");
        }
    }
}
