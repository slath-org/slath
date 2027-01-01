// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Projects inside a repository: named directories (their roots) that
//! merge requests touch, issues name, and people watch. They come from
//! `.slath/projects.toml` on the default branch and, without setup, from
//! the workspace manifests in the default branch's root directory (Cargo,
//! pnpm, uv, and Go workspaces), labeled as detected. Every invalid entry
//! is reported, and an entry with an error doesn't apply.

use std::collections::{BTreeMap, BTreeSet};

use crate::path_classes::invalid_name;
use crate::secret_scan::glob_match;
use crate::sensitive_paths;

/// The repository's file, read from the default branch only.
pub const FILE: &str = ".slath/projects.toml";
/// Largest file read, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024;
/// Most projects in effect, from the file and detection together.
pub const MAX_PROJECTS: usize = 500;
/// Longest root, in bytes.
pub const MAX_ROOT: usize = 1024;
/// Longest description, in bytes.
pub const MAX_DESCRIPTION: usize = 1024;
/// Most labels per project.
pub const MAX_LABELS: usize = 10;

/// A workspace kind projects are detected from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Detected {
    Cargo,
    Pnpm,
    Uv,
    Go,
}

impl Detected {
    pub const ALL: [Self; 4] = [Self::Cargo, Self::Pnpm, Self::Uv, Self::Go];

    /// The name in `detect` and the API.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Pnpm => "pnpm",
            Self::Uv => "uv",
            Self::Go => "go",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The workspace file in the root directory.
    #[must_use]
    pub fn workspace_file(self) -> &'static str {
        match self {
            Self::Cargo => "Cargo.toml",
            Self::Pnpm => "pnpm-workspace.yaml",
            Self::Uv => "pyproject.toml",
            Self::Go => "go.work",
        }
    }

    /// The file a member directory must have.
    fn member_file(self) -> &'static str {
        match self {
            Self::Cargo => "Cargo.toml",
            Self::Pnpm => "package.json",
            Self::Uv => "pyproject.toml",
            Self::Go => "go.mod",
        }
    }
}

/// One project in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    /// A directory path from the repository's root, without a trailing `/`.
    pub root: String,
    pub description: Option<String>,
    pub labels: Vec<String>,
    /// The workspace it was detected from; `None` for the file's.
    pub detected: Option<Detected>,
}

impl Project {
    /// Whether `path` is below the project's root (ASCII case-insensitive,
    /// as path classes match).
    #[must_use]
    pub fn contains(&self, path: &[u8]) -> bool {
        below(path, self.root.as_bytes())
    }
}

/// Whether `path` lies below the directory `root`, ignoring ASCII case.
fn below(path: &[u8], root: &[u8]) -> bool {
    path.len() > root.len()
        && path[root.len()] == b'/'
        && path[..root.len()].eq_ignore_ascii_case(root)
}

/// An error or notice, with the project it's about if there's one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub project: Option<String>,
    pub message: String,
}

fn issue(project: Option<&str>, message: String) -> Issue {
    Issue {
        project: project.map(str::to_owned),
        message,
    }
}

/// What detection reads from the default branch's tree.
#[derive(Debug, Clone, Default)]
pub struct Tree<'a> {
    /// The workspace files of the root directory, by kind.
    pub workspaces: Vec<(Detected, &'a str)>,
    /// The tree's file paths.
    pub files: &'a [Vec<u8>],
    /// Whether the tree had more files than `files`.
    pub cut: bool,
}

/// The projects in effect for a repository, with the file's errors and
/// notices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Projects {
    /// Sorted by name.
    projects: Vec<Project>,
    errors: Vec<Issue>,
    notices: Vec<Issue>,
    /// Which workspace kinds were read.
    detect: Vec<Detected>,
}

/// A project table of the file.
fn parse_table(name: &str, value: &toml::Value) -> Result<(Project, Vec<String>), String> {
    if let Some(why) = invalid_name(name) {
        return Err(format!("The project name {why}."));
    }
    let Some(table) = value.as_table() else {
        return Err("Must be a table with root = \"…\".".to_owned());
    };
    let mut project = Project {
        name: name.to_owned(),
        root: String::new(),
        description: None,
        labels: Vec::new(),
        detected: None,
    };
    let mut notes = Vec::new();
    for (key, v) in table {
        match key.as_str() {
            "root" => {
                let root = v.as_str().ok_or("root must be a directory path.")?;
                if let Some(why) = invalid_root(root) {
                    return Err(format!("The root {root:?} {why}."));
                }
                root.clone_into(&mut project.root);
            }
            // A description only informs, so a bad one is left out and the
            // project still applies.
            "description" => match v.as_str() {
                Some(d) if d.len() > MAX_DESCRIPTION => notes.push(format!(
                    "The description is longer than {} KiB; the project applies without it.",
                    MAX_DESCRIPTION / 1024
                )),
                Some(d) if d.trim().is_empty() => {}
                Some(d) => project.description = Some(d.trim().to_owned()),
                None => notes
                    .push("description must be text; the project applies without it.".to_owned()),
            },
            "labels" => {
                let list = v
                    .as_array()
                    .ok_or("labels must be a list of label names.")?;
                if list.len() > MAX_LABELS {
                    return Err(format!("Has more than {MAX_LABELS} labels."));
                }
                for l in list {
                    let l = l.as_str().ok_or("labels must be a list of label names.")?;
                    if !project.labels.iter().any(|x| x == l) {
                        project.labels.push(l.to_owned());
                    }
                }
            }
            other => {
                return Err(format!(
                    "Unknown key {other:?}; use root, description, and labels."
                ));
            }
        }
    }
    if project.root.is_empty() {
        return Err("Needs root = \"…\".".to_owned());
    }
    Ok((project, notes))
}

/// Why `root` isn't a project root, if it isn't.
#[must_use]
pub fn invalid_root(root: &str) -> Option<&'static str> {
    if root.is_empty() {
        return Some("is empty");
    }
    if root.len() > MAX_ROOT {
        return Some("is longer than 1 KiB");
    }
    if root.starts_with('/') || root.ends_with('/') {
        return Some("must not start or end with /");
    }
    if root.chars().any(char::is_control) {
        return Some("contains control characters");
    }
    if root
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Some("has an empty, . or .. part");
    }
    None
}

/// A directory path from a manifest: `./` and trailing `/` removed;
/// `None` for the root directory or a path leaving the repository.
fn clean_dir(s: &str) -> Option<String> {
    let mut s = s.trim();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    let s = s.trim_end_matches('/');
    if s.is_empty() || s == "." || s.starts_with('/') {
        return None;
    }
    if s.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return None;
    }
    Some(s.to_owned())
}

/// Member globs (included, excluded) of a workspace file.
type Members = (Vec<String>, Vec<String>);

fn string_list(v: Option<&toml::Value>, what: &str) -> Result<Vec<String>, String> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let list = v
        .as_array()
        .ok_or_else(|| format!("{what} must be a list of paths."))?;
    list.iter()
        .map(|x| {
            x.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{what} must be a list of paths."))
        })
        .collect()
}

/// The `members` and `exclude` of a TOML table at `path` (dotted keys).
fn toml_members(text: &str, path: &[&str]) -> Result<Option<Members>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.message().to_owned())?;
    let mut v: Option<&toml::Value> = None;
    let mut t = &table;
    for (i, key) in path.iter().enumerate() {
        let Some(next) = t.get(*key) else {
            return Ok(None);
        };
        if i + 1 == path.len() {
            v = Some(next);
        } else {
            let Some(inner) = next.as_table() else {
                return Ok(None);
            };
            t = inner;
        }
    }
    let Some(ws) = v.and_then(toml::Value::as_table) else {
        return Ok(None);
    };
    Ok(Some((
        string_list(ws.get("members"), "members")?,
        string_list(ws.get("exclude"), "exclude")?,
    )))
}

/// A YAML scalar of a plain list: quotes and a trailing comment removed.
fn yaml_scalar(s: &str) -> String {
    let s = s.trim();
    for q in ['\'', '"'] {
        if let Some(rest) = s.strip_prefix(q)
            && let Some(end) = rest.find(q)
        {
            return rest[..end].to_owned();
        }
    }
    let s = match s.find(" #") {
        Some(i) => &s[..i],
        None => s,
    };
    s.trim().to_owned()
}

/// `packages` of `pnpm-workspace.yaml`, the only key read: a block list
/// (`- 'apps/*'`) or a flow list (`['apps/*']`). `!` excludes.
fn pnpm_members(text: &str) -> Result<Option<Members>, String> {
    let mut lines = text.lines();
    let mut found = None;
    for line in lines.by_ref() {
        if let Some(rest) = line.strip_prefix("packages:") {
            found = Some(rest.trim().to_owned());
            break;
        }
    }
    let Some(rest) = found else {
        return Ok(None);
    };
    let mut items = Vec::new();
    let rest = yaml_scalar_line(&rest);
    if let Some(flow) = rest.strip_prefix('[') {
        let Some(flow) = flow.strip_suffix(']') else {
            return Err("packages must be a plain list of globs.".to_owned());
        };
        items.extend(flow.split(',').map(yaml_scalar).filter(|s| !s.is_empty()));
    } else if rest.is_empty() {
        for line in lines {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if !line.starts_with([' ', '\t', '-']) {
                break;
            }
            let Some(item) = t.strip_prefix('-') else {
                return Err("packages must be a plain list of globs.".to_owned());
            };
            items.push(yaml_scalar(item));
        }
    } else {
        return Err("packages must be a plain list of globs.".to_owned());
    }
    let (exclude, include): (Vec<String>, Vec<String>) =
        items.into_iter().partition(|s| s.starts_with('!'));
    Ok(Some((
        include,
        exclude
            .into_iter()
            .map(|s| s.trim_start_matches('!').to_owned())
            .collect(),
    )))
}

/// The rest of a `key:` line without a trailing comment.
fn yaml_scalar_line(s: &str) -> String {
    let s = s.trim();
    if s.starts_with('#') {
        return String::new();
    }
    match s.find(" #") {
        Some(i) => s[..i].trim().to_owned(),
        None => s.to_owned(),
    }
}

/// The `use` directories of `go.work`.
fn go_members(text: &str) -> Members {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let line = match line.find("//") {
            Some(i) => &line[..i],
            None => line,
        }
        .trim();
        if in_block {
            if line == ")" {
                in_block = false;
            } else if !line.is_empty() {
                out.push(line.trim_matches('"').to_owned());
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("use") else {
            continue;
        };
        let rest = rest.trim();
        if rest == "(" {
            in_block = true;
        } else if !rest.is_empty() && line.as_bytes().get(3).is_some_and(u8::is_ascii_whitespace) {
            out.push(rest.trim_matches('"').to_owned());
        }
    }
    (out, Vec::new())
}

/// A detected project's name from its directory, if it makes a valid one.
fn detected_name(dir: &str) -> Option<String> {
    let last = dir.rsplit('/').next().unwrap_or(dir);
    let name: String = last
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    invalid_name(&name).is_none().then_some(name)
}

impl Projects {
    /// The projects from the file's text (`None`: no file) and the tree.
    #[must_use]
    pub fn build(file: Option<&str>, tree: &Tree<'_>) -> Self {
        let mut out = Self {
            detect: Detected::ALL.to_vec(),
            ..Self::default()
        };
        let mut explicit = Vec::new();
        if let Some(text) = file {
            out.read_file(text, &mut explicit);
        }
        let detected = out.detect(tree);
        out.merge(explicit, detected, tree);
        out
    }

    fn read_file(&mut self, text: &str, explicit: &mut Vec<Project>) {
        if text.len() > MAX_FILE_BYTES {
            self.errors.push(issue(
                None,
                format!(
                    "The file is larger than {} KiB; only detected projects apply.",
                    MAX_FILE_BYTES / 1024
                ),
            ));
            return;
        }
        let table: toml::Table = match toml::from_str(text) {
            Ok(t) => t,
            Err(e) => {
                self.errors.push(issue(
                    None,
                    format!(
                        "The file isn’t valid TOML; only detected projects apply: {}",
                        e.message()
                    ),
                ));
                return;
            }
        };
        for (name, value) in &table {
            if name == "detect" {
                match string_list(Some(value), "detect").and_then(|l| {
                    l.iter()
                        .map(|s| Detected::parse(s).ok_or(()))
                        .collect::<Result<Vec<_>, ()>>()
                        .map_err(|()| String::new())
                }) {
                    Ok(mut kinds) => {
                        kinds.sort();
                        kinds.dedup();
                        self.detect = kinds;
                    }
                    Err(_) => self.errors.push(issue(
                        None,
                        "detect must be a list of cargo, pnpm, uv, and go; all four are read."
                            .to_owned(),
                    )),
                }
                continue;
            }
            match parse_table(name, value) {
                Ok((p, notes)) => {
                    for n in notes {
                        self.notices.push(issue(Some(name), n));
                    }
                    explicit.push(p);
                }
                Err(message) => self.errors.push(issue(Some(name), message)),
            }
        }
    }

    /// The projects of the workspaces `detect` names, sorted by root.
    fn detect(&mut self, tree: &Tree<'_>) -> Vec<Project> {
        let mut found: BTreeMap<String, Project> = BTreeMap::new();
        for kind in self.detect.clone() {
            let Some((_, text)) = tree.workspaces.iter().find(|(k, _)| *k == kind) else {
                continue;
            };
            let file = kind.workspace_file();
            let members = match kind {
                Detected::Cargo => toml_members(text, &["workspace"]),
                Detected::Uv => toml_members(text, &["tool", "uv", "workspace"]),
                Detected::Pnpm => pnpm_members(text),
                Detected::Go => Ok(Some(go_members(text))),
            };
            let (include, exclude) = match members {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(e) => {
                    self.errors.push(issue(
                        None,
                        format!("{file} doesn’t parse; no projects detected from it: {e}"),
                    ));
                    continue;
                }
            };
            let clean = |globs: Vec<String>| -> Vec<String> {
                globs.iter().filter_map(|g| clean_dir(g)).collect()
            };
            let (include, exclude) = (clean(include), clean(exclude));
            if let Some(bad) = include
                .iter()
                .chain(&exclude)
                .find(|g| sensitive_paths::invalid_glob(g).is_some())
            {
                self.errors.push(issue(
                    None,
                    format!(
                        "{file}: the member {bad:?} isn’t a path; no projects detected from it."
                    ),
                ));
                continue;
            }
            let member_file = kind.member_file();
            let dirs: BTreeSet<&[u8]> = tree
                .files
                .iter()
                .filter_map(|f| {
                    let (dir, base) = match f.iter().rposition(|&b| b == b'/') {
                        Some(i) => (&f[..i], &f[i + 1..]),
                        None => (&f[..0], f.as_slice()),
                    };
                    (base == member_file.as_bytes() && !dir.is_empty()).then_some(dir)
                })
                .collect();
            for dir in dirs {
                let matches =
                    |globs: &[String]| globs.iter().any(|g| glob_match(g.as_bytes(), dir));
                if !matches(&include) || matches(&exclude) {
                    continue;
                }
                let Ok(dir) = std::str::from_utf8(dir) else {
                    continue;
                };
                let key = dir.to_ascii_lowercase();
                if found.contains_key(&key) {
                    continue;
                }
                let Some(name) = detected_name(dir) else {
                    self.errors.push(issue(
                        None,
                        format!("{dir}: no usable name; name it in {FILE}."),
                    ));
                    continue;
                };
                found.insert(
                    key,
                    Project {
                        name,
                        root: dir.to_owned(),
                        description: None,
                        labels: Vec::new(),
                        detected: Some(kind),
                    },
                );
            }
        }
        if tree.cut && !self.detect.is_empty() {
            self.notices.push(issue(
                None,
                "The default branch has more files than Slath reads for detection; \
                 detected projects may be missing."
                    .to_owned(),
            ));
        }
        found.into_values().collect()
    }

    /// The file's projects, then the detected ones that don't clash.
    fn merge(&mut self, explicit: Vec<Project>, detected: Vec<Project>, tree: &Tree<'_>) {
        let mut kept: Vec<Project> = Vec::new();
        let same_root = |a: &Project, b: &Project| a.root.eq_ignore_ascii_case(&b.root);
        // The file's in name order.
        for p in explicit {
            if let Some(other) = kept.iter().find(|k| same_root(k, &p)) {
                self.errors.push(issue(
                    Some(&p.name),
                    format!(
                        "Has the same root as {}; only {} applies.",
                        other.name, other.name
                    ),
                ));
                continue;
            }
            kept.push(p);
        }
        for p in detected {
            // The file's project for the same directory replaces it.
            if kept.iter().any(|k| same_root(k, &p)) {
                continue;
            }
            if let Some(other) = kept.iter().find(|k| k.name == p.name) {
                self.errors.push(issue(
                    Some(&p.name),
                    format!(
                        "{}: detected with the name of {}’s project at {}; name it in {FILE}.",
                        p.root, other.name, other.root
                    ),
                ));
                continue;
            }
            kept.push(p);
        }
        if kept.len() > MAX_PROJECTS {
            self.errors.push(issue(
                None,
                format!("There are more than {MAX_PROJECTS} projects; the rest don’t apply."),
            ));
            kept.truncate(MAX_PROJECTS);
        }
        kept.sort_by(|a, b| a.name.cmp(&b.name));
        for inner in &kept {
            for outer in &kept {
                if inner.name != outer.name && below(inner.root.as_bytes(), outer.root.as_bytes()) {
                    self.notices.push(issue(
                        Some(&inner.name),
                        format!(
                            "{}’s root {} is inside {}’s; changes there touch both.",
                            inner.name, inner.root, outer.name
                        ),
                    ));
                }
            }
            if inner.detected.is_none()
                && !tree.cut
                && !tree.files.iter().any(|f| below(f, inner.root.as_bytes()))
            {
                self.notices.push(issue(
                    Some(&inner.name),
                    format!(
                        "{} isn’t a directory on the default branch yet.",
                        inner.root
                    ),
                ));
            }
        }
        self.projects = kept;
    }

    /// The projects in effect, by name.
    #[must_use]
    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    /// What's wrong with the file or a workspace manifest.
    #[must_use]
    pub fn errors(&self) -> &[Issue] {
        &self.errors
    }

    /// What's worth knowing but changes nothing.
    #[must_use]
    pub fn notices(&self) -> &[Issue] {
        &self.notices
    }

    /// The project named `name`, if it's in effect.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }

    /// The names of the projects that a file right in the directory
    /// `folder` touches.
    #[must_use]
    pub fn of_folder(&self, folder: &str) -> Vec<&str> {
        let touches =
            |p: &&Project| folder.eq_ignore_ascii_case(&p.root) || p.contains(folder.as_bytes());
        let touched = self.projects.iter().filter(touches);
        touched.map(|p| p.name.as_str()).collect()
    }

    /// The names of the projects `path` touches.
    #[must_use]
    pub fn of(&self, path: &[u8]) -> Vec<&str> {
        self.projects
            .iter()
            .filter(|p| p.contains(path))
            .map(|p| p.name.as_str())
            .collect()
    }
}

/// The distinct directories of `paths`, with the root directory as `""`.
#[must_use]
pub fn folders<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let folder = |p: &'a str| p.rsplit_once('/').map_or("", |(d, _)| d);
    let set: BTreeSet<&str> = paths.into_iter().map(folder).collect();
    set.into_iter().map(str::to_owned).collect()
}

/// The distinct directories of `paths` (not the root directory), for
/// recording which directories a revision changes.
#[must_use]
pub fn dirs<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let set: BTreeSet<&str> = paths
        .into_iter()
        .filter_map(|p| p.rsplit_once('/').map(|(d, _)| d))
        .collect();
    set.into_iter().map(str::to_owned).collect()
}

/// Whether any of `dirs` lies at or below `root`, as the list filters test
/// it in SQL.
#[must_use]
pub fn dirs_touch(dirs: &[String], root: &str) -> bool {
    dirs.iter()
        .any(|d| d.eq_ignore_ascii_case(root) || below(d.as_bytes(), root.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    fn build(file: Option<&str>, ws: &[(Detected, &str)], list: &[&str]) -> Projects {
        let f = files(list);
        Projects::build(
            file,
            &Tree {
                workspaces: ws.to_vec(),
                files: &f,
                cut: false,
            },
        )
    }

    fn names(p: &Projects) -> Vec<(&str, &str, Option<Detected>)> {
        p.projects()
            .iter()
            .map(|p| (p.name.as_str(), p.root.as_str(), p.detected))
            .collect()
    }

    #[test]
    fn the_file_names_projects_by_root() {
        let p = build(
            Some(
                "detect = []\n[web]\nroot = \"apps/web\"\ndescription = \" The front end. \"\n\
                 labels = [\"frontend\", \"frontend\"]\n[api]\nroot = \"apps/api\"\n",
            ),
            &[],
            &["apps/web/index.ts", "apps/api/main.go"],
        );
        assert_eq!(
            names(&p),
            vec![("api", "apps/api", None), ("web", "apps/web", None)]
        );
        let web = p.get("web").unwrap();
        assert_eq!(web.description.as_deref(), Some("The front end."));
        assert_eq!(web.labels, vec!["frontend"]);
        assert!(p.errors().is_empty() && p.notices().is_empty());
        assert_eq!(p.of(b"apps/web/src/a.ts"), vec!["web"]);
        assert_eq!(p.of(b"Apps/Web/a.ts"), vec!["web"], "case-insensitive");
        assert!(p.of(b"apps/website/a.ts").is_empty());
        assert!(
            p.of(b"apps/web").is_empty(),
            "the root itself isn’t below it"
        );
    }

    #[test]
    fn invalid_entries_are_reported_and_left_out() {
        let p = build(
            Some(
                "detect = []\n[Bad]\nroot = \"x\"\n[noroot]\ndescription = \"d\"\n\
                 [dots]\nroot = \"a/../b\"\n[unknown]\nroot = \"u\"\nowners = [\"alice\"]\n\
                 [one]\nroot = \"same\"\n[two]\nroot = \"Same\"\n",
            ),
            &[],
            &["same/x", "u/x", "x/y"],
        );
        assert_eq!(names(&p), vec![("one", "same", None)]);
        let errs: Vec<(Option<&str>, &str)> = p
            .errors()
            .iter()
            .map(|e| (e.project.as_deref(), e.message.as_str()))
            .collect();
        assert_eq!(
            errs,
            vec![
                (
                    Some("Bad"),
                    "The project name must start with a lowercase letter."
                ),
                (
                    Some("dots"),
                    "The root \"a/../b\" has an empty, . or .. part."
                ),
                (Some("noroot"), "Needs root = \"…\"."),
                (
                    Some("unknown"),
                    "Unknown key \"owners\"; use root, description, and labels."
                ),
                (Some("two"), "Has the same root as one; only one applies."),
            ]
        );
        let bad = build(Some("[x"), &[], &[]);
        assert!(
            bad.errors()[0]
                .message
                .starts_with("The file isn’t valid TOML")
        );
    }

    #[test]
    fn nested_and_missing_roots_are_notices() {
        let p = build(
            Some(
                "detect = []\n[web]\nroot = \"apps/web\"\n[admin]\nroot = \"apps/web/admin\"\n[later]\nroot = \"later\"\n",
            ),
            &[],
            &["apps/web/admin/a.ts"],
        );
        assert_eq!(p.projects().len(), 3);
        let notes: Vec<&str> = p.notices().iter().map(|n| n.message.as_str()).collect();
        assert_eq!(
            notes,
            vec![
                "admin’s root apps/web/admin is inside web’s; changes there touch both.",
                "later isn’t a directory on the default branch yet.",
            ]
        );
        assert_eq!(p.of(b"apps/web/admin/a.ts"), vec!["admin", "web"]);
    }

    #[test]
    fn workspaces_are_detected_without_setup() {
        let tree = [
            "Cargo.toml",
            "crates/core/Cargo.toml",
            "crates/http/Cargo.toml",
            "crates/http/src/lib.rs",
            "crates/old/Cargo.toml",
            "crates/notes/README.md",
            "packages/ui/package.json",
            "packages/skip/package.json",
            "py/my_lib/pyproject.toml",
            "svc/go.mod",
            "pyproject.toml",
        ];
        let p = build(
            None,
            &[
                (
                    Detected::Cargo,
                    "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/old\"]\n",
                ),
                (
                    Detected::Pnpm,
                    "# pnpm\npackages:\n  - 'packages/*' # all\n  - \"!packages/skip\"\nonlyBuiltDependencies: []\n",
                ),
                (Detected::Uv, "[tool.uv.workspace]\nmembers = [\"py/*\"]\n"),
                (
                    Detected::Go,
                    "go 1.24\n\nuse (\n\t./svc // service\n\t.\n)\n",
                ),
            ],
            &tree,
        );
        assert_eq!(
            names(&p),
            vec![
                ("core", "crates/core", Some(Detected::Cargo)),
                ("http", "crates/http", Some(Detected::Cargo)),
                ("my-lib", "py/my_lib", Some(Detected::Uv)),
                ("svc", "svc", Some(Detected::Go)),
                ("ui", "packages/ui", Some(Detected::Pnpm)),
            ]
        );
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        // `detect` narrows it; the file's project replaces a detected one.
        let p = build(
            Some("detect = [\"cargo\"]\n[engine]\nroot = \"crates/core\"\n"),
            &[
                (Detected::Cargo, "[workspace]\nmembers = [\"crates/*\"]\n"),
                (Detected::Go, "use ./svc\n"),
            ],
            &tree,
        );
        assert_eq!(
            names(&p),
            vec![
                ("engine", "crates/core", None),
                ("http", "crates/http", Some(Detected::Cargo)),
                ("old", "crates/old", Some(Detected::Cargo)),
            ]
        );
    }

    #[test]
    fn detection_reports_clashes_and_bad_manifests() {
        let p = build(
            Some("[core]\nroot = \"lib/core\"\n"),
            &[
                (
                    Detected::Cargo,
                    "[workspace]\nmembers = [\"crates/*\", \"libs/*\"]\n",
                ),
                (Detected::Pnpm, "packages: {a: 1}\n"),
                (Detected::Uv, "[tool.uv.workspace]\nmembers = \"py\"\n"),
            ],
            &[
                "lib/core/x",
                "crates/core/Cargo.toml",
                "libs/2d/Cargo.toml",
                "libs/http/Cargo.toml",
                "crates/http/Cargo.toml",
            ],
        );
        assert_eq!(
            names(&p),
            vec![
                ("core", "lib/core", None),
                ("http", "crates/http", Some(Detected::Cargo)),
            ]
        );
        let errs: Vec<&str> = p.errors().iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            errs,
            vec![
                "libs/2d: no usable name; name it in .slath/projects.toml.",
                "pnpm-workspace.yaml doesn’t parse; no projects detected from it: \
                 packages must be a plain list of globs.",
                "pyproject.toml doesn’t parse; no projects detected from it: \
                 members must be a list of paths.",
                "crates/core: detected with the name of core’s project at lib/core; \
                 name it in .slath/projects.toml.",
                "libs/http: detected with the name of http’s project at crates/http; \
                 name it in .slath/projects.toml.",
            ]
        );
    }

    #[test]
    fn pnpm_flow_lists_and_go_single_uses() {
        assert_eq!(
            pnpm_members("packages: ['a/*', \"!a/b\"]\n").unwrap(),
            Some((vec!["a/*".to_owned()], vec!["a/b".to_owned()]))
        );
        assert_eq!(pnpm_members("other: 1\n").unwrap(), None);
        assert_eq!(
            go_members("use ./a\nuse \"./b\"\nusefoo x\n").0,
            vec!["./a", "./b"]
        );
    }

    #[test]
    fn dirs_are_distinct_and_touch_by_prefix() {
        let d = dirs(["a/b/c.rs", "a/b/d.rs", "top.md", "A/x/y"]);
        assert_eq!(d, vec!["A/x", "a/b"]);
        assert!(dirs_touch(&d, "a"));
        assert!(dirs_touch(&d, "a/b"));
        assert!(dirs_touch(&d, "a/x"), "case-insensitive");
        assert!(!dirs_touch(&d, "a/b/c"));
        assert!(!dirs_touch(&d, "ab"));
    }
}
