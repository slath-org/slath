// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Facts about a diff: what Slath itself sees in it, as opposed to what
//! anyone claims about it. They're computed from Git alone on every read
//! (nothing is stored), for a merge request revision's whole diff and for
//! each change version's own diff, so Git-made, jj-made, and mixed stacks
//! with the same trees get the same facts. What Git says about a diff
//! depends only on its object IDs, so that part is cached in memory; the
//! repository's sensitive paths, a work order's scope, and the allowlist
//! are applied on every read. Where something can't be computed exactly,
//! `incomplete` says so; a fact is never guessed.

use slath_core::authz::Subject;
use slath_core::facts::{Format, PackageChanges, dependency_file};
use slath_core::ids::RepoId;
use slath_core::secret_scan::glob_match;
use slath_git::ObjectId;
use slath_git::diff::{FileDiff, LineKind, Status};
use slath_git::object::{Blob, ObjectReader};

use crate::Services;
use crate::error::{Result, ServiceError};

/// The largest raw diff read for facts (as for the diff views).
const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;

/// How big a diff is.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Size {
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
}

/// A dependency manifest or lockfile the diff changes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DependencyFact {
    pub path: String,
    pub ecosystem: &'static str,
    /// Whether its packages were compared.
    pub packages: bool,
    #[serde(flatten)]
    pub changes: PackageChanges,
}

/// A file whose mode changed, or an added executable or symbolic link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ModeChange {
    pub path: String,
    pub old_mode: Option<String>,
    pub new_mode: String,
}

/// A possible secret on an added line; never with its text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SecretFact {
    pub path: String,
    pub line: u32,
    pub rule: String,
    /// The rule's description, for people.
    pub description: String,
    /// `warn` or `block`.
    pub tier: &'static str,
}

/// An added line with hidden characters (bidi controls, zero-width or tag
/// characters).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HiddenFact {
    pub path: String,
    pub line: u32,
    /// Its distinct hidden characters in order, as `U+XXXX`.
    pub code_points: Vec<String>,
    /// Whether the file is an agent instruction file.
    pub instructions: bool,
}

/// A commit whose message has a `Signed-off-by:` trailer with a bot's
/// address: agents can't certify the Developer Certificate of Origin.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SignOffFact {
    pub commit: String,
    pub bot: String,
}

/// The addresses in the `Signed-off-by:` trailers of a commit message's
/// last paragraph, in lower case.
#[must_use]
pub fn sign_off_addresses(message: &str) -> Vec<String> {
    let trimmed = message.trim_end();
    let last = trimmed.rsplit("\n\n").next().unwrap_or(trimmed);
    let mut out: Vec<String> = Vec::new();
    for line in last.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("signed-off-by") {
            continue;
        }
        let Some(start) = value.rfind('<') else {
            continue;
        };
        let Some(len) = value[start + 1..].find('>') else {
            continue;
        };
        let email = value[start + 1..start + 1 + len].trim().to_lowercase();
        if !email.is_empty() && !out.contains(&email) {
            out.push(email);
        }
    }
    out
}

/// The most hidden-character lines one diff's facts list.
pub const HIDDEN_MAX: usize = 200;

/// A path class the diff touches, with its changed paths.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ClassFact {
    pub class: String,
    pub paths: Vec<String>,
    /// The class's description on the default branch, for the page; the
    /// API serves it with the classes, not with each diff's facts.
    #[serde(skip)]
    pub description: Option<String>,
}

/// A project the diff touches, with its changed paths.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProjectFact {
    pub project: String,
    pub paths: Vec<String>,
}

/// The facts of one diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Facts {
    pub size: Size,
    /// Changed paths no glob of the work order's scope matches; `None`
    /// without a work order or a scope.
    pub outside_scope: Option<Vec<String>>,
    /// Where the scope comes from: `order` (its own scope) or `plan` (its
    /// approved plan's paths); `None` without one.
    pub scope_source: Option<&'static str>,
    pub sensitive_paths: Vec<String>,
    /// The path classes with a changed path, by class name.
    pub classes: Vec<ClassFact>,
    /// The projects with a changed path, by name.
    pub projects: Vec<ProjectFact>,
    pub dependencies: Vec<DependencyFact>,
    /// Test files that it adds or changes. The page shows them only as a part
    /// of the diff.
    pub changed_tests: Vec<String>,
    pub deleted_tests: Vec<String>,
    pub added_binaries: Vec<String>,
    pub mode_changes: Vec<ModeChange>,
    /// Added lines with hidden characters, those in agent instruction
    /// files first.
    pub hidden_characters: Vec<HiddenFact>,
    pub secrets: Vec<SecretFact>,
    /// Commits signed off by a bot, one entry per commit and bot.
    pub bot_sign_offs: Vec<SignOffFact>,
    /// What couldn't be computed exactly, in words.
    pub incomplete: Vec<String>,
    /// The protection rules (`deleted_tests`, `secrets`, …) whose facts
    /// couldn't be checked in full: a rule on one of them needs a person as
    /// if the fact were there, since a limit must not let a change through
    /// unseen.
    #[serde(skip)]
    pub unchecked: Vec<&'static str>,
    /// Every changed path (a rename: old and new), for review tiers.
    #[serde(skip)]
    pub paths: Vec<String>,
    /// The issues of the owner files the diff changes, as they are at its
    /// head.
    pub owner_files: Vec<crate::owner_checks::OwnerIssue>,
}

/// Adds `path` to `name`'s fact, once.
fn add_class_path(classes: &mut Vec<ClassFact>, name: &str, path: &str) {
    match classes.iter_mut().find(|c| c.class == name) {
        Some(c) if !c.paths.iter().any(|p| p == path) => c.paths.push(path.to_owned()),
        Some(_) => {}
        None => classes.push(ClassFact {
            class: name.to_owned(),
            paths: vec![path.to_owned()],
            description: None,
        }),
    }
}

fn text(p: &[u8]) -> String {
    String::from_utf8_lossy(p).into_owned()
}

/// The paths a file's change touches: a rename or copy both.
fn touched(f: &FileDiff) -> Vec<&[u8]> {
    match f.status {
        Status::Renamed | Status::Copied if f.old_path != f.new_path => {
            vec![&f.old_path, &f.new_path]
        }
        _ => vec![f.path()],
    }
}

/// The file's added lines joined, with each one's line number.
fn added_text(f: &FileDiff) -> (Vec<u8>, Vec<u32>) {
    let mut out = Vec::new();
    let mut numbers = Vec::new();
    for l in f.hunks.iter().flat_map(|h| &h.lines) {
        if l.kind == LineKind::Added {
            out.extend_from_slice(&l.text);
            out.push(b'\n');
            numbers.push(l.new_no.unwrap_or(0));
        }
    }
    (out, numbers)
}

/// What Git alone says about one file, before the repository's settings
/// (sensitive paths, a scope, the allowlist) are applied.
#[derive(Debug, Clone)]
struct GitFile {
    /// The paths its change touches (a rename: old and new).
    touched: Vec<String>,
    /// Its old path, if the change deletes it.
    deleted: Option<String>,
    added_binary: Option<String>,
    mode_change: Option<ModeChange>,
    dependency: Option<DependencyFact>,
    /// The scanner's findings on its added lines, with fingerprints.
    secrets: Vec<(SecretFact, String)>,
    /// Its added lines with hidden characters: line and code points.
    hidden: Vec<(u32, Vec<String>)>,
}

/// What Git alone says about a diff. It depends only on the two object
/// IDs (and the instance's limits and rules), so it's cached by them.
#[derive(Debug, Clone, Default)]
pub(crate) struct GitFacts {
    size: Size,
    files: Vec<GitFile>,
    /// Each commit of the range with the addresses of its sign-offs.
    sign_offs: Vec<(String, Vec<String>)>,
    incomplete: Vec<String>,
    /// As [`Facts::unchecked`].
    unchecked: Vec<&'static str>,
}

/// A diff: its repository, base (`None`: the empty tree), and head.
type Key = (RepoId, Option<String>, String);

/// The Git part of recent diffs' facts, at most `limits.facts_cache_entries`
/// of them; the oldest goes first. Object IDs never change what they name,
/// so an entry never goes stale.
#[derive(Default)]
pub struct FactsCache {
    entries: std::sync::Mutex<Entries>,
}

/// The cached facts, and their keys oldest first.
type Entries = (
    std::collections::HashMap<Key, std::sync::Arc<GitFacts>>,
    std::collections::VecDeque<Key>,
);

impl FactsCache {
    fn get(&self, k: &Key) -> Option<std::sync::Arc<GitFacts>> {
        self.entries.lock().ok()?.0.get(k).cloned()
    }

    fn put(&self, k: Key, v: std::sync::Arc<GitFacts>, max: usize) {
        let Ok(mut e) = self.entries.lock() else {
            return;
        };
        let (map, order) = &mut *e;
        if max == 0 || map.contains_key(&k) {
            return;
        }
        while map.len() >= max {
            match order.pop_front() {
                Some(old) => {
                    map.remove(&old);
                }
                None => break,
            }
        }
        order.push_back(k.clone());
        map.insert(k, v);
    }
}

impl Services {
    /// The facts of `base..head` in `repo` (from the empty tree without a
    /// base). `scope` is the work order's path scope, if it has one.
    pub async fn diff_facts(
        &self,
        repo: (RepoId, &str),
        base: Option<&ObjectId>,
        head: &ObjectId,
        scope: Option<&[String]>,
    ) -> Result<Facts> {
        let (repo, default_branch) = repo;
        let git = self.git_facts(repo, base, head).await?;
        let sensitive = self.sensitive_paths(repo).await?;
        let classes = self.path_classes(repo, default_branch).await;
        let projects = self.projects_at(repo, default_branch).await?;
        let is_test = |p: &str| classes.is_test(p.as_bytes());
        let allowlist = self.allowlist(repo, default_branch).await;
        let in_scope = |p: &str| {
            scope.is_none_or(|globs| globs.iter().any(|g| glob_match(g.as_bytes(), p.as_bytes())))
        };
        let mut facts = Facts {
            size: git.size.clone(),
            incomplete: git.incomplete.clone(),
            unchecked: git.unchecked.clone(),
            ..Facts::default()
        };
        let mut outside = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let instructions = classes.get("instructions");
        for f in &git.files {
            let path = f.touched.last().cloned().unwrap_or_default();
            let is_instructions = instructions.is_some_and(|c| c.matches(path.as_bytes()));
            facts
                .hidden_characters
                .extend(f.hidden.iter().map(|(line, code_points)| HiddenFact {
                    path: path.clone(),
                    line: *line,
                    code_points: code_points.clone(),
                    instructions: is_instructions,
                }));
            for p in &f.touched {
                if seen.insert(p.as_str()) {
                    facts.paths.push(p.clone());
                }
                if sensitive.matches(p.as_bytes()) && !facts.sensitive_paths.contains(p) {
                    facts.sensitive_paths.push(p.clone());
                }
                if !in_scope(p) && !outside.contains(p) {
                    outside.push(p.clone());
                }
                for name in classes.of(p.as_bytes()) {
                    add_class_path(&mut facts.classes, name, p);
                }
                for name in projects.projects.of(p.as_bytes()) {
                    match facts.projects.iter_mut().find(|x| x.project == name) {
                        Some(x) if !x.paths.contains(p) => x.paths.push(p.clone()),
                        Some(_) => {}
                        None => facts.projects.push(ProjectFact {
                            project: name.to_owned(),
                            paths: vec![p.clone()],
                        }),
                    }
                }
            }
            match &f.deleted {
                Some(path) if is_test(path) => facts.deleted_tests.push(path.clone()),
                Some(_) => {}
                // Nobody knows which files a diff deletes that's too large.
                None if git.unchecked.contains(&"deleted_tests") => {}
                // A renamed one by its new path.
                None => {
                    let path = f.touched.last().filter(|p| is_test(p));
                    facts.changed_tests.extend(path.cloned());
                }
            }
            facts.added_binaries.extend(f.added_binary.clone());
            facts.mode_changes.extend(f.mode_change.clone());
            facts.dependencies.extend(f.dependency.clone());
            facts.secrets.extend(
                f.secrets
                    .iter()
                    .filter(|(x, print)| !allowlist.allows(Some(&x.path), print))
                    .map(|(x, _)| x.clone()),
            );
        }
        for c in &mut facts.classes {
            c.description = classes.get(&c.class).and_then(|k| k.description.clone());
        }
        facts.outside_scope = scope.map(|_| outside);
        facts.classes.sort_by(|a, b| a.class.cmp(&b.class));
        facts.projects.sort_by(|a, b| a.project.cmp(&b.project));
        // Instruction files first; otherwise in diff order.
        facts.hidden_characters.sort_by_key(|h| !h.instructions);
        let owners = self
            .owners_of(
                git.sign_offs
                    .iter()
                    .flat_map(|(_, e)| e.iter().map(String::as_str)),
            )
            .await?;
        for (commit, emails) in &git.sign_offs {
            for e in emails {
                if let Some(o) = owners.get(e).filter(|o| o.bot)
                    && !facts
                        .bot_sign_offs
                        .iter()
                        .any(|x| x.commit == *commit && x.bot == o.name)
                {
                    facts.bot_sign_offs.push(SignOffFact {
                        commit: commit.clone(),
                        bot: o.name.clone(),
                    });
                }
            }
        }
        if facts.hidden_characters.len() > HIDDEN_MAX {
            facts.hidden_characters.truncate(HIDDEN_MAX);
            facts.incomplete.push(format!(
                "More than {HIDDEN_MAX} added lines have hidden characters; the first {HIDDEN_MAX} are listed."
            ));
        }
        Ok(facts)
    }

    /// The Git part of `base..head`'s facts, from the cache or computed.
    async fn git_facts(
        &self,
        repo: RepoId,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<std::sync::Arc<GitFacts>> {
        let key: Key = (
            repo,
            base.map(|b| b.as_str().to_owned()),
            head.as_str().to_owned(),
        );
        if let Some(hit) = self.facts_cache.get(&key) {
            return Ok(hit);
        }
        let computed = std::sync::Arc::new(self.compute_git_facts(repo, base, head).await?);
        self.facts_cache.put(
            key,
            computed.clone(),
            self.config.limits.facts_cache_entries,
        );
        Ok(computed)
    }

    async fn compute_git_facts(
        &self,
        repo: RepoId,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<GitFacts> {
        let dir = self.repo_path(repo);
        let (raw, cut) = slath_git::browse::diff(
            &self.runner,
            &dir,
            base,
            head,
            slath_git::browse::DiffOptions::default(),
            MAX_DIFF_BYTES,
        )
        .await
        .map_err(ServiceError::internal)?;
        let mut git = GitFacts::default();
        let max = self.config.limits.review_max_commits;
        let mut messages =
            slath_git::browse::messages_range(&self.runner, &dir, base, head, max + 1)
                .await
                .map_err(ServiceError::internal)?;
        if messages.len() > max {
            // Oldest first: keep the newest `max`.
            messages.drain(..messages.len() - max);
            git.incomplete.push(format!(
                "More than {max} commits: only the newest {max} were checked for sign-offs."
            ));
            git.unchecked.push("bot_sign_offs");
        }
        git.sign_offs = messages
            .into_iter()
            .map(|(oid, msg)| (oid.as_str().to_owned(), sign_off_addresses(&msg)))
            .filter(|(_, e)| !e.is_empty())
            .collect();
        if cut {
            // Too big to read: only the paths and the size are known.
            let (files, additions, deletions) =
                slath_git::browse::shortstat(&self.runner, &dir, base, head)
                    .await
                    .map_err(ServiceError::internal)?;
            git.size = Size {
                files,
                additions,
                deletions,
            };
            let paths = slath_git::browse::changed_paths(&self.runner, &dir, base, head)
                .await
                .map_err(ServiceError::internal)?;
            git.files = paths
                .iter()
                .map(|p| GitFile {
                    touched: vec![text(p)],
                    deleted: None,
                    added_binary: None,
                    mode_change: None,
                    dependency: None,
                    secrets: Vec::new(),
                    hidden: Vec::new(),
                })
                .collect();
            git.incomplete.push(format!(
                "The diff is larger than {} MiB: only its paths and size were checked.",
                MAX_DIFF_BYTES / 1024 / 1024
            ));
            git.unchecked.extend([
                "dependencies",
                "deleted_tests",
                "added_binaries",
                "mode_changes",
                "hidden_characters",
                "secrets",
            ]);
            return Ok(git);
        }
        let diff = slath_git::diff::parse(&raw, usize::MAX, usize::MAX);
        let mut reader = ObjectReader::open(&self.runner, &dir)
            .await
            .map_err(ServiceError::internal)?;
        let mut scanned: u64 = 0;
        let scan_max = self.config.limits.secret_scan_push_max_bytes.get();
        git.size.files = diff.files.len();
        for f in &diff.files {
            git.size.additions += f.additions as usize;
            git.size.deletions += f.deletions as usize;
            let mode_change = match (&f.old_mode, &f.new_mode) {
                (Some(old), Some(new)) if old != new && f.status != Status::Deleted => {
                    Some(ModeChange {
                        path: text(f.path()),
                        old_mode: Some(old.clone()),
                        new_mode: new.clone(),
                    })
                }
                (None, Some(new))
                    if f.status == Status::Added && (new == "100755" || new == "120000") =>
                {
                    Some(ModeChange {
                        path: text(f.path()),
                        old_mode: None,
                        new_mode: new.clone(),
                    })
                }
                _ => None,
            };
            let dependency = self
                .dependency_fact(&mut reader, f, &mut git.incomplete)
                .await?;
            let mut file = GitFile {
                touched: touched(f).into_iter().map(text).collect(),
                deleted: (f.status == Status::Deleted).then(|| text(&f.old_path)),
                added_binary: (matches!(f.status, Status::Added | Status::Copied) && f.binary)
                    .then(|| text(f.path())),
                mode_change,
                dependency,
                secrets: Vec::new(),
                hidden: if f.binary { Vec::new() } else { hidden_in(f) },
            };
            let (added, numbers) = added_text(f);
            if !f.binary && !added.is_empty() {
                scanned += added.len() as u64;
                if scanned > scan_max {
                    if !git.incomplete.iter().any(|n| n.contains("secret")) {
                        git.incomplete.push(format!(
                            "Only the first {scan_max} bytes of added text were scanned for \
                             secrets (limits.secret_scan_push_max_bytes)."
                        ));
                        git.unchecked.push("secrets");
                    }
                } else {
                    file.secrets = secrets_in(self, f, &added, &numbers);
                }
            }
            git.files.push(file);
        }
        Ok(git)
    }

    /// The fact for `f` if it's a dependency manifest or lockfile.
    async fn dependency_fact(
        &self,
        reader: &mut ObjectReader,
        f: &FileDiff,
        incomplete: &mut Vec<String>,
    ) -> Result<Option<DependencyFact>> {
        let Some((ecosystem, format)) = dependency_file(f.path()) else {
            return Ok(None);
        };
        let path = text(f.path());
        let mut fact = DependencyFact {
            path: path.clone(),
            ecosystem: ecosystem.as_str(),
            packages: false,
            changes: PackageChanges::default(),
        };
        if format == Format::Unparsed {
            return Ok(Some(fact));
        }
        let max = self.config.limits.facts_file_max_bytes.get();
        let limit = usize::try_from(max).unwrap_or(usize::MAX);
        let mut sides = Vec::new();
        for blob in [&f.old_blob, &f.new_blob] {
            let Some(oid) = blob else {
                sides.push(Some(Default::default()));
                continue;
            };
            let oid = ObjectId::parse(oid).map_err(ServiceError::internal)?;
            let data = match reader
                .read_blob(&oid, limit)
                .await
                .map_err(ServiceError::internal)?
            {
                Blob::Data(d) => d,
                Blob::TooLarge { .. } => {
                    incomplete.push(format!(
                        "{path} is larger than limits.facts_file_max_bytes ({max} bytes): \
                         its packages weren't compared."
                    ));
                    sides.push(None);
                    break;
                }
            };
            match slath_core::facts::packages(format, &data) {
                Ok(p) => sides.push(Some(p)),
                Err(e) => {
                    incomplete.push(format!(
                        "{path} couldn't be read ({e}): its packages weren't compared."
                    ));
                    sides.push(None);
                    break;
                }
            }
        }
        if let [Some(old), Some(new)] = &sides[..] {
            fact.packages = true;
            fact.changes = slath_core::facts::compare(old, new);
        }
        Ok(Some(fact))
    }

    /// The facts of a merge request's revision `revision` (default: the
    /// current one), or of the change version `commit` in it.
    pub async fn mr_facts(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
        revision: Option<i32>,
        commit: Option<&str>,
    ) -> Result<Facts> {
        let (a, m) = self.mr(subject, ns, repo, number).await?;
        let (base, head) = self.mr_diff_range(&m, revision, commit).await?;
        self.mr_diff_facts(&a.repo, &m, base.as_ref(), &head).await
    }

    /// The facts of what `m` would land: its current revision's merge base
    /// to `m`'s head (a prefix that lands has a head of its own); `None`
    /// without a revision.
    pub(crate) async fn mr_landing_facts(
        &self,
        repo: &slath_db::repos::Repo,
        m: &slath_db::merge_requests::MergeRequest,
    ) -> Result<Option<Facts>> {
        let Some(rev) = slath_db::merge_requests::revisions(&self.pool, m.id)
            .await?
            .pop()
        else {
            return Ok(None);
        };
        let parse = |s: &str| ObjectId::parse(s).map_err(ServiceError::internal);
        let base = rev.merge_base_oid.as_deref().map(parse).transpose()?;
        let head = parse(m.head_oid.as_deref().unwrap_or(&rev.head_oid))?;
        Ok(Some(
            self.mr_diff_facts(repo, m, base.as_ref(), &head).await?,
        ))
    }

    /// The facts of `base..head` of merge request `m`.
    pub(crate) async fn mr_diff_facts(
        &self,
        repo: &slath_db::repos::Repo,
        m: &slath_db::merge_requests::MergeRequest,
        base: Option<&ObjectId>,
        head: &ObjectId,
    ) -> Result<Facts> {
        let scope = self.order_scope(m).await?;
        let mut facts = self
            .diff_facts(
                (repo.id, &repo.default_branch),
                base,
                head,
                scope.as_ref().map(|(globs, _)| globs.as_slice()),
            )
            .await?;
        facts.scope_source = scope.map(|(_, source)| source);
        facts.owner_files = self
            .changed_owner_file_issues(repo, &facts.paths, head)
            .await?;
        Ok(facts)
    }
}

/// The added lines of `f` with hidden characters, each with its line
/// number and distinct code points.
fn hidden_in(f: &FileDiff) -> Vec<(u32, Vec<String>)> {
    f.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == LineKind::Added)
        .filter_map(|l| {
            let text = String::from_utf8_lossy(&l.text);
            let found = slath_core::hidden_chars::code_points(&text);
            (!found.is_empty()).then(|| (l.new_no.unwrap_or(0), found))
        })
        .collect()
}

/// The scanner's findings on `f`'s added lines, each with its fingerprint
/// for the allowlist.
fn secrets_in(
    s: &Services,
    f: &FileDiff,
    added: &[u8],
    numbers: &[u32],
) -> Vec<(SecretFact, String)> {
    let path = text(f.path());
    s.scan_rules
        .scan(added)
        .into_iter()
        .map(|hit| {
            (
                SecretFact {
                    path: path.clone(),
                    line: hit
                        .line
                        .checked_sub(1)
                        .and_then(|i| numbers.get(i))
                        .copied()
                        .unwrap_or(0),
                    rule: hit.rule,
                    description: hit.description,
                    tier: hit.tier.as_str(),
                },
                hit.fingerprint,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Key {
        (
            RepoId::from_uuid(uuid::Uuid::nil()),
            None,
            format!("{n:040}"),
        )
    }

    #[test]
    fn sign_offs_come_from_the_last_paragraphs_trailers() {
        let m = "Fix it\n\nSigned-off-by: in the body <body@example.com>\n\nSigned-off-by: Ci Bot <CI@Example.com>\nsigned-off-by:a <a@x>\nCo-authored-by: b <b@x>\nSigned-off-by: no address\nSigned-off-by: Ci Bot <ci@example.com>\n";
        assert_eq!(sign_off_addresses(m), ["ci@example.com", "a@x"]);
        assert!(sign_off_addresses("Just a title").is_empty());
    }

    #[test]
    fn the_cache_keeps_the_newest_entries() {
        let c = FactsCache::default();
        for n in 0..3 {
            c.put(key(n), std::sync::Arc::default(), 2);
        }
        assert!(c.get(&key(0)).is_none());
        assert!(c.get(&key(1)).is_some() && c.get(&key(2)).is_some());
        // Putting an entry again keeps it where it is.
        c.put(key(1), std::sync::Arc::default(), 2);
        c.put(key(3), std::sync::Arc::default(), 2);
        assert!(c.get(&key(1)).is_none() && c.get(&key(3)).is_some());
        // Without room, nothing is kept.
        let none = FactsCache::default();
        none.put(key(0), std::sync::Arc::default(), 0);
        assert!(none.get(&key(0)).is_none());
    }
}
