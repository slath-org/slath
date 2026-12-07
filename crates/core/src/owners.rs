// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Owner files: `OWNERS.toml` in any directory names the people and teams
//! who own that directory and everything below it, and `[[files]]` tables
//! give some files their own owners or exclude them. A path's **area** is
//! what decides its owners: the first matching table in the nearest owner
//! file that has one, else the nearest owner file. A table adds owners to
//! the path's directory owners unless it says `inherit = false`; directory
//! owners are those of the nearest owner file and of its parents, up to
//! and including the first with `inherit = false`.
//!
//! The files come from the default branch only. Nothing here does IO, and
//! names aren't resolved: the caller knows users and teams.

use std::collections::BTreeMap;

use crate::secret_scan::glob_match;
use crate::sensitive_paths;

/// The name of an owner file, in any directory.
pub const FILE: &str = "OWNERS.toml";
/// Largest owner file read, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024;
/// Most names in one `owners` list.
pub const MAX_OWNERS: usize = 50;
/// Most `[[files]]` tables in one file.
pub const MAX_TABLES: usize = 100;
/// Most approvals an area can need.
pub const MAX_APPROVALS: u8 = 10;

/// A `[[files]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesRule {
    /// Globs relative to the file's directory.
    pub paths: Vec<String>,
    /// Path classes of the default branch.
    pub classes: Vec<String>,
    pub owners: Vec<String>,
    pub approvals: Option<u8>,
    /// Also the path's directory owners (default true).
    pub inherit: bool,
    /// These files need no owner.
    pub exclude: bool,
}

/// One owner file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerFile {
    /// Its directory from the root, without a trailing `/`; empty for the
    /// root.
    pub dir: String,
    pub owners: Vec<String>,
    pub approvals: u8,
    /// Owners of parent directories own this one too (default true).
    pub inherit: bool,
    pub files: Vec<FilesRule>,
}

/// Whether `s` is a user name or `org/team`, as owner lists name them.
fn valid_owner(s: &str) -> bool {
    let part = |p: &str| {
        (1..=40).contains(&p.len())
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    };
    match s.split_once('/') {
        Some((org, team)) => part(org) && part(team),
        None => part(s),
    }
}

fn names(v: &toml::Value, key: &str) -> Result<Vec<String>, String> {
    let list = v
        .as_array()
        .ok_or_else(|| format!("{key} must be a list of names."))?;
    if list.len() > MAX_OWNERS {
        return Err(format!("{key} names more than {MAX_OWNERS}."));
    }
    let mut out = Vec::new();
    for n in list {
        let n = n
            .as_str()
            .ok_or_else(|| format!("{key} must be a list of names."))?
            .trim()
            .trim_start_matches('@');
        if !valid_owner(n) {
            return Err(format!("{n:?} in {key} isn't a user name or org/team."));
        }
        if !out.iter().any(|o: &String| o == n) {
            out.push(n.to_owned());
        }
    }
    Ok(out)
}

fn approvals(v: &toml::Value) -> Result<u8, String> {
    v.as_integer()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| (1..=MAX_APPROVALS).contains(n))
        .ok_or_else(|| format!("approvals must be a number from 1 to {MAX_APPROVALS}."))
}

fn flag(v: &toml::Value, key: &str) -> Result<bool, String> {
    v.as_bool()
        .ok_or_else(|| format!("{key} must be true or false."))
}

fn files_rule(n: usize, v: &toml::Value) -> Result<FilesRule, String> {
    let at = |m: String| format!("[[files]] {n}: {m}");
    let table = v
        .as_table()
        .ok_or_else(|| at("must be a table.".to_owned()))?;
    let mut r = FilesRule {
        paths: Vec::new(),
        classes: Vec::new(),
        owners: Vec::new(),
        approvals: None,
        inherit: true,
        exclude: false,
    };
    for (key, v) in table {
        match key.as_str() {
            "paths" => {
                let list = v
                    .as_array()
                    .ok_or_else(|| at("paths must be a list of globs.".to_owned()))?;
                for g in list {
                    let g = g
                        .as_str()
                        .ok_or_else(|| at("paths must be a list of globs.".to_owned()))?;
                    if let Some(why) = sensitive_paths::invalid_glob(g) {
                        return Err(at(format!("the path {g:?} {why}.")));
                    }
                    r.paths.push(g.to_owned());
                }
            }
            "classes" => {
                let list = v
                    .as_array()
                    .ok_or_else(|| at("classes must be a list of names.".to_owned()))?;
                for c in list {
                    let c = c
                        .as_str()
                        .ok_or_else(|| at("classes must be a list of names.".to_owned()))?;
                    if let Some(why) = crate::path_classes::invalid_name(c) {
                        return Err(at(format!("the class name {c:?} {why}.")));
                    }
                    r.classes.push(c.to_owned());
                }
            }
            "owners" => r.owners = names(v, "owners").map_err(at)?,
            "approvals" => r.approvals = Some(approvals(v).map_err(at)?),
            "inherit" => r.inherit = flag(v, "inherit").map_err(at)?,
            "exclude" => r.exclude = flag(v, "exclude").map_err(at)?,
            other => {
                return Err(at(format!(
                    "unknown key {other:?}; use paths, classes, owners, approvals, inherit, and exclude."
                )));
            }
        }
    }
    if r.paths.is_empty() && r.classes.is_empty() {
        return Err(at("needs paths or classes.".to_owned()));
    }
    if r.exclude && (!r.owners.is_empty() || r.approvals.is_some()) {
        return Err(at("exclude can't come with owners or approvals.".to_owned()));
    }
    if !r.exclude && r.owners.is_empty() && !r.inherit {
        return Err(at("names no owners and doesn't inherit any.".to_owned()));
    }
    Ok(r)
}

/// Parses the owner file of directory `dir` (empty for the root).
///
/// # Errors
///
/// What's wrong with it, in words.
pub fn parse(dir: &str, text: &str) -> Result<OwnerFile, String> {
    if text.len() > MAX_FILE_BYTES {
        return Err(format!(
            "The file is larger than {} KiB.",
            MAX_FILE_BYTES / 1024
        ));
    }
    let table: toml::Table =
        toml::from_str(text).map_err(|e| format!("The file isn't valid TOML: {}", e.message()))?;
    let mut f = OwnerFile {
        dir: dir.trim_end_matches('/').to_owned(),
        owners: Vec::new(),
        approvals: 1,
        inherit: true,
        files: Vec::new(),
    };
    for (key, v) in &table {
        match key.as_str() {
            "owners" => f.owners = names(v, "owners")?,
            "approvals" => f.approvals = approvals(v)?,
            "inherit" => f.inherit = flag(v, "inherit")?,
            "files" => {
                let list = v
                    .as_array()
                    .ok_or_else(|| "files must be [[files]] tables.".to_owned())?;
                if list.len() > MAX_TABLES {
                    return Err(format!("More than {MAX_TABLES} [[files]] tables."));
                }
                for (i, t) in list.iter().enumerate() {
                    f.files.push(files_rule(i + 1, t)?);
                }
            }
            other => {
                return Err(format!(
                    "Unknown key {other:?}; use owners, approvals, inherit, and [[files]]."
                ));
            }
        }
    }
    Ok(f)
}

/// Which area decides a path's owners.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AreaKey {
    /// The deciding owner file's directory; `None` for unowned paths.
    pub dir: Option<String>,
    /// The table of that file, by position.
    pub table: Option<usize>,
}

/// A path's area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub key: AreaKey,
    /// "web/", "/" for the root, "db/ **/*.sql" for a table, or "unowned".
    pub name: String,
    /// Owner names, most specific first; empty for unowned paths, whose
    /// owners are the maintainers.
    pub owners: Vec<String>,
    pub approvals: u8,
}

/// What owns a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    Owned(Area),
    /// No owner file covers it: the maintainers own it.
    Unowned,
    /// A table excludes it, or a folding path class holds it.
    Excluded,
    /// An owner file it depends on has errors: the path of that file and
    /// what's wrong.
    Broken {
        file: String,
        message: String,
    },
}

/// The owner files of a tree, by directory, with those that have errors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    files: BTreeMap<String, Result<OwnerFile, String>>,
}

/// The directory of an owner file's path (`web/OWNERS.toml` -> `web`), if
/// it's an owner file.
#[must_use]
pub fn dir_of(path: &str) -> Option<&str> {
    if path == FILE {
        return Some("");
    }
    path.strip_suffix(FILE)?.strip_suffix('/')
}

fn file_path(dir: &str) -> String {
    if dir.is_empty() {
        FILE.to_owned()
    } else {
        format!("{dir}/{FILE}")
    }
}

fn dir_name(dir: &str) -> String {
    if dir.is_empty() {
        "/".to_owned()
    } else {
        format!("{dir}/")
    }
}

impl Rules {
    /// The rules from owner files, as `(path of the file, its text)`;
    /// texts that aren't UTF-8 are `None`.
    pub fn from_files<'a>(files: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Self {
        let mut out = Self::default();
        for (path, text) in files {
            let Some(dir) = dir_of(path) else { continue };
            let parsed = match text {
                Some(t) => parse(dir, t),
                None => Err("The file isn't UTF-8 text.".to_owned()),
            };
            out.files.insert(dir.to_owned(), parsed);
        }
        out
    }

    /// Records that the owner file at `path` can't be read, with why.
    pub fn insert_error(&mut self, path: &str, message: impl Into<String>) {
        if let Some(dir) = dir_of(path) {
            self.files.insert(dir.to_owned(), Err(message.into()));
        }
    }

    /// The owner files that parse, by directory.
    pub fn files(&self) -> impl Iterator<Item = &OwnerFile> {
        self.files.values().filter_map(|f| f.as_ref().ok())
    }

    /// Whether any owner file exists.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The files with errors: their paths and what's wrong.
    pub fn errors(&self) -> impl Iterator<Item = (String, &str)> {
        self.files
            .iter()
            .filter_map(|(d, f)| f.as_ref().err().map(|e| (file_path(d), e.as_str())))
    }

    /// The owners of the directory `dir` itself (not of its `[[files]]`
    /// tables): those of its nearest owner file and the parents', up to the
    /// first that doesn't inherit. Empty when no owner file covers it or one
    /// it depends on has errors.
    #[must_use]
    pub fn directory_owners(&self, dir: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut d = dir;
        loop {
            match self.files.get(d) {
                Some(Ok(f)) => {
                    for o in &f.owners {
                        if !out.contains(o) {
                            out.push(o.clone());
                        }
                    }
                    if !f.inherit {
                        break;
                    }
                }
                Some(Err(_)) => return Vec::new(),
                None => {}
            }
            if d.is_empty() {
                break;
            }
            d = d.rsplit_once('/').map_or("", |(p, _)| p);
        }
        out
    }

    /// What owns `path` (from the root). `classes` are the path classes it's
    /// in, `folded` whether one of them folds.
    #[must_use]
    pub fn resolve(&self, path: &str, classes: &[String], folded: bool) -> Resolved {
        if folded {
            return Resolved::Excluded;
        }
        // The owner files of its directory and the parents, nearest first.
        let mut chain: Vec<&OwnerFile> = Vec::new();
        let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        loop {
            match self.files.get(dir) {
                Some(Ok(f)) => chain.push(f),
                Some(Err(e)) => {
                    return Resolved::Broken {
                        file: file_path(dir),
                        message: e.clone(),
                    };
                }
                None => {}
            }
            if dir.is_empty() {
                break;
            }
            dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
        }
        let Some(nearest) = chain.first() else {
            return Resolved::Unowned;
        };
        let lower = path.to_ascii_lowercase();
        let table = chain.iter().find_map(|f| {
            let rel = if f.dir.is_empty() {
                lower.as_str()
            } else {
                lower
                    .strip_prefix(&f.dir.to_ascii_lowercase())
                    .and_then(|r| r.strip_prefix('/'))
                    .unwrap_or("")
            };
            f.files
                .iter()
                .position(|r| {
                    r.paths
                        .iter()
                        .any(|g| glob_match(g.to_ascii_lowercase().as_bytes(), rel.as_bytes()))
                        || r.classes.iter().any(|c| classes.contains(c))
                })
                .map(|i| (*f, i))
        });
        // The directory owners: nearest first, up to the first that
        // doesn't inherit.
        let mut directory: Vec<&str> = Vec::new();
        for f in &chain {
            directory.extend(f.owners.iter().map(String::as_str));
            if !f.inherit {
                break;
            }
        }
        let mut owners: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            if !owners.iter().any(|o| o == n) {
                owners.push(n.to_owned());
            }
        };
        let area = match table {
            Some((f, i)) => {
                let r = &f.files[i];
                if r.exclude {
                    return Resolved::Excluded;
                }
                r.owners.iter().for_each(|n| add(n));
                if r.inherit {
                    directory.iter().for_each(|n| add(n));
                }
                let first = r
                    .paths
                    .first()
                    .cloned()
                    .or_else(|| r.classes.first().map(|c| format!("class {c}")))
                    .unwrap_or_default();
                Area {
                    key: AreaKey {
                        dir: Some(f.dir.clone()),
                        table: Some(i),
                    },
                    name: format!("{} {first}", dir_name(&f.dir)),
                    owners,
                    approvals: r.approvals.unwrap_or(f.approvals),
                }
            }
            None => {
                directory.iter().for_each(|n| add(n));
                Area {
                    key: AreaKey {
                        dir: Some(nearest.dir.clone()),
                        table: None,
                    },
                    name: dir_name(&nearest.dir),
                    owners,
                    approvals: nearest.approvals,
                }
            }
        };
        Resolved::Owned(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(files: &[(&str, &str)]) -> Rules {
        Rules::from_files(files.iter().map(|(p, t)| (*p, Some(*t))))
    }

    fn owned(r: &Resolved) -> &Area {
        match r {
            Resolved::Owned(a) => a,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn directory_owners_inherit_up_to_a_stop() {
        let r = rules(&[
            ("OWNERS.toml", "owners = [\"root\"]"),
            ("apps/OWNERS.toml", "owners = [\"alice\", \"root\"]"),
            (
                "apps/web/OWNERS.toml",
                "owners = [\"wendy\"]\ninherit = false",
            ),
        ]);
        assert_eq!(r.directory_owners("apps/api"), vec!["alice", "root"]);
        assert_eq!(r.directory_owners("apps/web/admin"), vec!["wendy"]);
        assert_eq!(r.directory_owners("lib"), vec!["root"]);
        assert!(Rules::default().directory_owners("lib").is_empty());
        let broken = rules(&[("OWNERS.toml", "owners = 1")]);
        assert!(broken.directory_owners("lib").is_empty());
    }

    #[test]
    fn files_parse_and_refuse_what_they_must() {
        let f = parse(
            "db",
            r#"owners = ["@alice", "acme/dba"]
approvals = 2
inherit = false
[[files]]
paths = ["**/*.sql"]
owners = ["carol"]
[[files]]
classes = ["generated"]
exclude = true
"#,
        )
        .unwrap();
        assert_eq!(f.owners, ["alice", "acme/dba"]);
        assert_eq!((f.approvals, f.inherit, f.files.len()), (2, false, 2));
        assert!(f.files[1].exclude);
        for bad in [
            "owner = [\"alice\"]",
            "owners = \"alice\"",
            "owners = [\"not a name\"]",
            "approvals = 0",
            "approvals = 11",
            "[[files]]\nowners = [\"a\"]",
            "[[files]]\npaths = [\"/abs\"]\nowners = [\"a\"]",
            "[[files]]\npaths = [\"x\"]\nexclude = true\nowners = [\"a\"]",
            "[[files]]\npaths = [\"x\"]\ninherit = false",
            "[[files]]\nclasses = [\"Bad\"]\nowners = [\"a\"]",
            "not toml [",
        ] {
            assert!(parse("", bad).is_err(), "{bad}");
        }
        assert_eq!(dir_of("OWNERS.toml"), Some(""));
        assert_eq!(dir_of("a/b/OWNERS.toml"), Some("a/b"));
        assert_eq!(dir_of("a/XOWNERS.toml"), None);
    }

    #[test]
    fn areas_inherit_until_a_file_stops_it() {
        let r = rules(&[
            ("OWNERS.toml", "owners = [\"root\"]"),
            ("web/OWNERS.toml", "owners = [\"wendy\"]"),
            (
                "web/vendor/OWNERS.toml",
                "owners = [\"victor\"]\ninherit = false",
            ),
        ]);
        let a = owned(&r.resolve("web/app/main.ts", &[], false)).clone();
        assert_eq!(
            (a.name.as_str(), a.owners.clone()),
            ("web/", vec!["wendy".into(), "root".into()])
        );
        let v = owned(&r.resolve("web/vendor/lib.js", &[], false)).clone();
        assert_eq!(v.owners, ["victor"]);
        let top = owned(&r.resolve("README.md", &[], false)).clone();
        assert_eq!(
            (top.name.as_str(), top.owners.clone()),
            ("/", vec!["root".into()])
        );
        assert_eq!(rules(&[]).resolve("a", &[], false), Resolved::Unowned);
        let nested = rules(&[("web/OWNERS.toml", "owners = [\"wendy\"]")]);
        assert_eq!(nested.resolve("api/x.rs", &[], false), Resolved::Unowned);
    }

    #[test]
    fn tables_beat_directories_and_can_exclude() {
        let r = rules(&[
            (
                "OWNERS.toml",
                "owners = [\"root\"]\n[[files]]\npaths = [\"**/*.sql\"]\nowners = [\"acme/dba\"]\napprovals = 2\n[[files]]\npaths = [\"**/gen/**\"]\nexclude = true",
            ),
            (
                "web/OWNERS.toml",
                "owners = [\"wendy\"]\n[[files]]\nclasses = [\"migration\"]\nowners = [\"mia\"]\ninherit = false",
            ),
        ]);
        // The root's table reaches below web/, with web's directory owners.
        let sql = owned(&r.resolve("web/q.sql", &[], false)).clone();
        assert_eq!(sql.name, "/ **/*.sql");
        assert_eq!(sql.owners, ["acme/dba", "wendy", "root"]);
        assert_eq!(sql.approvals, 2);
        // The nearest file's table wins, here by class, without inheriting.
        let mig = owned(&r.resolve("web/m/1.sql", &["migration".into()], false)).clone();
        assert_eq!(
            (mig.name.as_str(), mig.owners.clone()),
            ("web/ class migration", vec!["mia".into()])
        );
        assert_eq!(r.resolve("web/gen/a.ts", &[], false), Resolved::Excluded);
        assert_eq!(r.resolve("web/a.ts", &[], true), Resolved::Excluded);
        // Globs match without regard to case, relative to their file.
        assert_eq!(owned(&r.resolve("DB/X.SQL", &[], false)).name, "/ **/*.sql");
    }

    #[test]
    fn a_broken_file_breaks_what_it_covers() {
        let r = Rules::from_files([
            ("OWNERS.toml", Some("owners = [\"root\"]")),
            ("web/OWNERS.toml", Some("owner = 1")),
            ("bin/OWNERS.toml", None),
        ]);
        assert!(
            matches!(r.resolve("web/a.ts", &[], false), Resolved::Broken { ref file, .. } if file == "web/OWNERS.toml")
        );
        assert!(matches!(
            r.resolve("bin/x", &[], false),
            Resolved::Broken { .. }
        ));
        assert_eq!(owned(&r.resolve("api/a.rs", &[], false)).owners, ["root"]);
        assert_eq!(r.errors().count(), 2);
    }
}
