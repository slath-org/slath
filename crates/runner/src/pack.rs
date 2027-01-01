// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Makes one file of what an artifact is to have, and the other way around.
//!
//! This is a program of its own where the steps run, and not a part of the
//! helper, so that it can be stopped like a step.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::hash::{hash_file, matches};
use crate::tarball;

/// Most of what the best level saves, in a fraction of the time.
const LEVEL: i64 = 3;

/// From this size on, ZIP files need longer fields.
const LARGE: u64 = 4_000_000_000;

/// What the program is to do. It's read from a file, and the answer is
/// written beside it, as [`answer`] names it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Pack {
        /// Where paths start that aren't absolute.
        directory: String,
        /// One path or pattern per line. `!` in front takes files away.
        patterns: String,
        with_hidden: bool,
        /// The archive to write, if there's more than one file.
        archive: String,
    },
    Unpack {
        archive: String,
        directory: String,
    },
    PackCache {
        /// The directory of the job. Paths that aren't absolute start at
        /// `work` in it.
        root: String,
        /// As for an artifact.
        patterns: String,
        archive: String,
    },
    UnpackCache {
        archive: String,
        root: String,
    },
}

/// What was packed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packed {
    pub count: usize,
    /// Its name, if it's just one file, which stays where it is.
    pub file: Option<String>,
    /// Where the archive or the one file is.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Where the answer to an order is.
pub fn answer(order: &str) -> String {
    format!("{order}.done")
}

/// Carries out the order in a file.
pub fn work(order: &Path) -> Result<(), String> {
    let text = std::fs::read(order).map_err(|e| e.to_string())?;
    let done = match serde_json::from_slice(&text).map_err(|e| e.to_string())? {
        Order::Pack {
            directory,
            patterns,
            with_hidden,
            archive,
        } => pack(
            (Path::new(&directory), &patterns),
            with_hidden,
            Path::new(&archive),
        ),
        Order::Unpack { archive, directory } => {
            let count = unpack(Path::new(&archive), Path::new(&directory));
            count.map(|count| Packed {
                count,
                ..Packed::default()
            })
        }
        Order::PackCache {
            root,
            patterns,
            archive,
        } => tarball::pack(Path::new(&root), &patterns, Path::new(&archive)),
        Order::UnpackCache { archive, root } => {
            let count = tarball::unpack(Path::new(&archive), Path::new(&root));
            count.map(|count| Packed {
                count,
                ..Packed::default()
            })
        }
    };
    let text = serde_json::to_vec(&done).map_err(|e| e.to_string())?;
    let path = answer(&order.display().to_string());
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// A line that says what an artifact or a cache is to have, as an absolute
/// path.
pub(crate) struct Pattern {
    is_wanted: bool,
    parts: Vec<String>,
}

impl Pattern {
    /// One for each line that has any.
    pub fn all(lines: &str, directory: &Path) -> Vec<Self> {
        let lines = lines.lines();
        lines
            .filter_map(|line| Self::new(line, directory))
            .collect()
    }

    fn new(line: &str, directory: &Path) -> Option<Self> {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (is_wanted, path) = match line.strip_prefix('!') {
            Some(rest) => (false, rest.trim_start()),
            None => (true, line),
        };
        let start = directory.display().to_string();
        let start = if path.starts_with('/') { "" } else { &start };
        let mut parts: Vec<String> = Vec::new();
        for part in start.split('/').chain(path.split('/')) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part.to_owned()),
            }
        }
        Some(Self { is_wanted, parts })
    }

    /// The path up to the first part that stands for several.
    fn start(&self) -> &[String] {
        let is_open = |part: &String| part.contains(['*', '?']);
        let end = self.parts.iter().position(is_open);
        &self.parts[..end.unwrap_or(self.parts.len())]
    }
}

pub(crate) fn path_of(parts: &[String]) -> PathBuf {
    Path::new("/").join(parts.iter().collect::<PathBuf>())
}

/// The files that the patterns name, by their paths in the artifact: from
/// the directory that all of them have in common.
fn find(
    (directory, patterns): (&Path, &str),
    with_hidden: bool,
) -> Result<BTreeMap<String, PathBuf>, String> {
    let patterns = Pattern::all(patterns, directory);
    let mut walk = Walk::new(&patterns);
    walk.with_hidden = with_hidden;
    walk.top = Pattern::new(".", directory).map_or_else(Vec::new, |top| top.parts);
    let common = starts(&patterns).into_iter().reduce(|a, b| {
        let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
        &a[..same]
    });
    let common = common.unwrap_or_default().len();
    let found = walk.all()?.into_iter().map(|parts| {
        // The one file that they name is in no directory.
        let from = common.min(parts.len().saturating_sub(1));
        (parts[from..].join("/"), path_of(&parts))
    });
    Ok(found.collect())
}

/// Where to look for what the patterns name.
fn starts(patterns: &[Pattern]) -> Vec<&[String]> {
    let wanted = patterns.iter().filter(|pattern| pattern.is_wanted);
    wanted.map(Pattern::start).collect()
}

pub(crate) struct Walk<'a> {
    patterns: &'a [Pattern],
    with_hidden: bool,
    /// Whether links and directories are found as such, instead of the
    /// files that they lead to.
    pub as_it_is: bool,
    /// The workspace. Its own name doesn't matter.
    top: Vec<String>,
    found: Vec<Vec<String>>,
    /// The directories that it's in, to notice a link to one of them.
    inside: Vec<(u64, u64)>,
}

impl<'a> Walk<'a> {
    pub const fn new(patterns: &'a [Pattern]) -> Self {
        Self {
            patterns,
            with_hidden: true,
            as_it_is: false,
            top: Vec::new(),
            found: Vec::new(),
            inside: Vec::new(),
        }
    }

    /// The paths that the patterns name, a directory before what's in it.
    pub fn all(mut self) -> Result<Vec<Vec<String>>, String> {
        let starts = starts(self.patterns);
        for (n, start) in starts.iter().enumerate() {
            // Another one covers it.
            let is_part = |(other, parts): (usize, &&[String])| {
                start.starts_with(parts) && (parts.len() < start.len() || other < n)
            };
            if !starts.iter().enumerate().any(is_part) {
                self.look(&mut start.to_vec())?;
            }
        }
        Ok(self.found)
    }

    fn is_wanted(&self, parts: &[String]) -> bool {
        let last = self.patterns.iter().rev().find(|pattern| {
            let glob: Vec<&str> = pattern.parts.iter().map(String::as_str).collect();
            matches(&glob, parts)
        });
        last.is_some_and(|pattern| pattern.is_wanted)
    }

    /// For an artifact, links are followed, as on GitHub: it has the files.
    fn look(&mut self, parts: &mut Vec<String>) -> Result<(), String> {
        let is_hidden = parts.last().is_some_and(|name| name.starts_with('.'));
        if is_hidden && !self.with_hidden && !self.top.starts_with(parts) {
            return Ok(());
        }
        let path = path_of(parts);
        let at = |e: io::Error| format!("{}: {e}", path.display());
        let about = match self.as_it_is {
            true => std::fs::symlink_metadata(&path),
            false => std::fs::metadata(&path),
        };
        let about = match about {
            Ok(about) => about,
            // Also a link that leads nowhere.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(at(e)),
        };
        let is_found = about.is_file() || about.is_symlink() || (about.is_dir() && self.as_it_is);
        if is_found && self.is_wanted(parts) {
            self.found.push(parts.clone());
        }
        if about.is_dir() {
            let id = (about.dev(), about.ino());
            if self.inside.contains(&id) {
                return Ok(());
            }
            self.inside.push(id);
            for entry in std::fs::read_dir(&path).map_err(at)? {
                let name = entry.map_err(at)?.file_name();
                let Some(name) = name.to_str() else {
                    let path = path.join(&name);
                    return Err(format!("{}: its name isn’t UTF-8", path.display()));
                };
                parts.push(name.to_owned());
                self.look(parts)?;
                parts.pop();
            }
            self.inside.pop();
        }
        Ok(())
    }
}

/// Writes the files that match into an archive, unless it's just one.
fn pack(what: (&Path, &str), with_hidden: bool, archive: &Path) -> Result<Packed, String> {
    let mut files = find(what, with_hidden)?;
    files.retain(|_, path| path != archive);
    let mut packed = Packed {
        count: files.len(),
        ..Packed::default()
    };
    let path = match files.first_key_value() {
        None => return Ok(packed),
        Some((name, path)) if files.len() == 1 => {
            let name = name.rsplit('/').next().unwrap_or(name);
            packed.file = Some(name.to_owned());
            path.clone()
        }
        Some(_) => {
            write(&files, archive)?;
            archive.to_owned()
        }
    };
    let at = |e: io::Error| format!("{}: {e}", path.display());
    let hash = hash_file(&path).map_err(at)?;
    packed.sha256 = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    packed.size = std::fs::metadata(&path).map_err(at)?.len();
    let text = path.to_str();
    let text = text.ok_or_else(|| format!("{}: its name isn’t UTF-8", path.display()))?;
    text.clone_into(&mut packed.path);
    Ok(packed)
}

/// The same files always become the same archive: they're in the order of
/// their names, and without their times.
fn write(files: &BTreeMap<String, PathBuf>, archive: &Path) -> Result<(), String> {
    let at = |path: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = File::create(archive).map_err(|e| at(archive, &e))?;
    let mut writer = ZipWriter::new(BufWriter::new(file));
    for (name, path) in files {
        let mut file = File::open(path).map_err(|e| at(path, &e))?;
        let about = file.metadata().map_err(|e| at(path, &e))?;
        let is_executable = about.permissions().mode() & 0o100 != 0;
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(LEVEL))
            .unix_permissions(if is_executable { 0o755 } else { 0o644 })
            .large_file(about.len() >= LARGE);
        let started = writer.start_file(name.as_str(), options);
        started.map_err(|e| at(path, &e))?;
        io::copy(&mut file, &mut writer).map_err(|e| at(path, &e))?;
    }
    let writer = writer.finish().map_err(|e| at(archive, &e))?;
    let written = writer.into_inner().map_err(|e| at(archive, &e))?;
    drop(written);
    Ok(())
}

/// Puts the files of an archive into a directory, over those that are
/// there. Returns how many.
fn unpack(archive: &Path, directory: &Path) -> Result<usize, String> {
    let file = File::open(archive).map_err(|e| e.to_string())?;
    let archive = ZipArchive::new(BufReader::new(file));
    let mut archive = archive.map_err(|e| e.to_string())?;
    let mut count = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        // Another job made the archive, maybe not with this program.
        let path = entry.enclosed_name().filter(|_| !entry.is_symlink());
        let path = path.ok_or_else(|| format!("file {} can’t be unpacked", index + 1))?;
        let path = directory.join(path);
        let at = |e: io::Error| format!("{}: {e}", path.display());
        if entry.is_dir() {
            std::fs::create_dir_all(&path).map_err(at)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(at)?;
        }
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(at(e)),
            _ => {}
        }
        let is_executable = entry.unix_mode().is_some_and(|mode| mode & 0o100 != 0);
        let mode = if is_executable { 0o777 } else { 0o666 };
        let mut options = std::fs::OpenOptions::new();
        let file = options.write(true).create_new(true).mode(mode).open(&path);
        io::copy(&mut entry, &mut file.map_err(at)?).map_err(at)?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn put(at: &Path, files: &[&str]) {
        for file in files {
            let path = at.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file).unwrap();
        }
    }

    #[test]
    fn conf_ci_10_an_artifact_has_the_files_that_github_would_take() {
        let directory = tempfile::tempdir().unwrap();
        let at = directory.path();
        put(
            at,
            &[
                "dist/a.js",
                "dist/css/b.css",
                "dist/.map",
                "dist/.cache/c",
                "README.md",
                ".env",
                "x/dist/d.js",
            ],
        );
        let names = |patterns: &str, with_hidden| -> Vec<String> {
            find((at, patterns), with_hidden)
                .unwrap()
                .into_keys()
                .collect()
        };
        for (patterns, expected) in [
            // From the directory that's named.
            ("dist", &["a.js", "css/b.css"][..]),
            ("./dist/", &["a.js", "css/b.css"]),
            ("dist/css/b.css", &["b.css"]),
            // From the part without a pattern.
            ("dist/**/*.css", &["css/b.css"]),
            ("**/*.js", &["dist/a.js", "x/dist/d.js"]),
            // From what several have in common.
            ("dist/css\nREADME.md", &["README.md", "dist/css/b.css"]),
            ("dist/a.js\ndist/css/b.css", &["a.js", "css/b.css"]),
            ("dist/a.js\ndist/a.js", &["a.js"]),
            ("dist\n# not this\n\n!dist/**/*.css", &["a.js"]),
            ("x/../dist/a.js", &["a.js"]),
            (".env", &[]),
            ("missing\n!dist", &[]),
        ] {
            assert_eq!(names(patterns, false), expected, "{patterns}");
        }
        assert_eq!(names(".env", true), [".env"]);
        let all = [".cache/c", ".map", "a.js", "css/b.css"];
        assert_eq!(names("dist", true), all);
        assert_eq!(names(&format!("{}/dist", at.display()), true), all);
    }

    #[test]
    fn links_are_followed_but_not_in_circles() {
        let directory = tempfile::tempdir().unwrap();
        let at = directory.path();
        put(at, &["a/b/c", "d"]);
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(to, at.join(name)).unwrap();
        link("..", "a/b/up");
        link("../d", "a/d");
        link("missing", "a/nothing");
        let found = find((at, "a"), false).unwrap();
        assert_eq!(found.into_keys().collect::<Vec<_>>(), ["b/c", "d"]);
    }

    #[test]
    fn conf_ci_10_files_come_out_as_they_went_in() {
        let directory = tempfile::tempdir().unwrap();
        let at = directory.path();
        put(at, &["out/a", "out/b/c", "one/file.txt"]);
        let run = at.join("out/run.sh");
        std::fs::write(&run, "#!/bin/sh").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        let archive = at.join("archive");
        let packed = pack((at, "out"), false, &archive).unwrap();
        assert_eq!((packed.count, &packed.file), (3, &None));
        assert_eq!(packed.size, std::fs::metadata(&archive).unwrap().len());

        let to = at.join("to");
        put(&to, &["a", "other"]);
        assert_eq!(unpack(&archive, &to).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(to.join("a")).unwrap(), "out/a");
        assert_eq!(std::fs::read_to_string(to.join("b/c")).unwrap(), "out/b/c");
        assert!(to.join("other").exists());
        let mode = std::fs::metadata(to.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o100, 0o100);

        // The same files have the same hash, whenever they were made.
        std::fs::remove_file(at.join("out/a")).unwrap();
        put(at, &["out/a"]);
        let again = pack((at, "out"), false, &at.join("again")).unwrap();
        assert_eq!(again.sha256, packed.sha256);

        let one = pack((at, "one"), false, &archive).unwrap();
        assert_eq!(one.file.as_deref(), Some("file.txt"));
        assert_eq!(one.path, at.join("one/file.txt").display().to_string());
        assert_eq!(
            pack((at, "none"), false, &archive).unwrap(),
            Packed::default()
        );
    }

    #[test]
    fn conf_ci_04_an_archive_stays_in_its_directory() {
        let directory = tempfile::tempdir().unwrap();
        let at = directory.path();
        for name in ["../out", "/etc/out", "a/../../out"] {
            let archive = at.join("archive");
            let mut writer = ZipWriter::new(File::create(&archive).unwrap());
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.finish().unwrap();
            let to = at.join("to");
            std::fs::create_dir_all(&to).unwrap();
            let _ = unpack(&archive, &to);
            assert!(!at.join("out").exists() && !Path::new("/etc/out").exists());
        }
        let archive = at.join("archive");
        let mut writer = ZipWriter::new(File::create(&archive).unwrap());
        let options = SimpleFileOptions::default();
        writer.add_symlink("link", "/etc", options).unwrap();
        writer.finish().unwrap();
        assert!(unpack(&archive, &at.join("to")).is_err());
    }
}
