// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Checking owner files and showing what they cover: errors (which break
//! the owners requirement) and warnings per file, unowned folders, stale
//! owners, suggestions from review history, and the conversion of a
//! `CODEOWNERS` file into owner files, proposed as a merge request.

use std::collections::{BTreeMap, HashMap};

use slath_core::authz::{Action, Role, Subject, UserKind, UserState};
use slath_core::owners::{OwnerFile, Resolved, Rules};
use slath_db::repos::Repo;
use slath_git::ObjectId;
use slath_git::args::RefName;
use slath_git::merge;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::merge_requests::NewMr;
use crate::repos::RepoAccess;

/// One problem of an owner file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OwnerIssue {
    pub path: String,
    /// `error` (breaks the owners requirement) or `warning`.
    pub level: &'static str,
    pub message: String,
    /// The owner it's about, for owners who can't approve anymore.
    #[serde(skip)]
    pub owner: Option<String>,
}

/// A folder whose files no owner file covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unowned {
    pub folder: String,
    pub files: usize,
}

/// A named owner who can't approve anymore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stale {
    pub name: String,
    pub why: String,
    pub files: Vec<String>,
}

/// People whose approvals counted on merged changes of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub folder: String,
    pub people: Vec<(String, usize)>,
}

/// What the Owners page shows.
#[derive(Debug, Clone, Default)]
pub struct OwnersView {
    pub files: Vec<(String, Vec<OwnerIssue>)>,
    pub unowned: Vec<Unowned>,
    pub unowned_cut: bool,
    pub files_cut: bool,
    pub stale: Vec<Stale>,
    pub suggestions: Vec<Suggestion>,
    /// The `CODEOWNERS` file of the default branch, if any.
    pub codeowners: Option<String>,
}

/// Most unowned folders listed.
const UNOWNED_SHOWN: usize = 100;
/// Most people suggested per folder.
const SUGGESTED: usize = 5;
/// Merged merge requests looked at for suggestions.
const HISTORY_MRS: i64 = 100;

fn path_of(dir: &str) -> String {
    if dir.is_empty() {
        slath_core::owners::FILE.to_owned()
    } else {
        format!("{dir}/{}", slath_core::owners::FILE)
    }
}

impl Services {
    /// The issues of `files`: errors for unknown names and bots, warnings
    /// for owners without write access, empty teams, and tables that
    /// match no file of `tree` (paths with their path classes).
    pub(crate) async fn owner_file_issues(
        &self,
        repo: &Repo,
        files: &[&OwnerFile],
        tree: &[(String, Vec<String>)],
    ) -> Result<Vec<OwnerIssue>> {
        let mut out = Vec::new();
        let mut seen: HashMap<String, Option<(&'static str, String)>> = HashMap::new();
        for f in files {
            let path = path_of(&f.dir);
            let mut names: Vec<&String> = f.owners.iter().collect();
            names.extend(f.files.iter().flat_map(|t| t.owners.iter()));
            for n in names {
                if !seen.contains_key(n) {
                    let issue = self.owner_name_issue(repo, n).await?;
                    seen.insert(n.clone(), issue);
                }
                if let Some((level, message)) = &seen[n]
                    && !out
                        .iter()
                        .any(|i: &OwnerIssue| i.path == path && &i.message == message)
                {
                    out.push(OwnerIssue {
                        path: path.clone(),
                        level,
                        message: message.clone(),
                        owner: (*level == "warning").then(|| n.clone()),
                    });
                }
            }
            for (i, t) in f.files.iter().enumerate() {
                let prefix = if f.dir.is_empty() {
                    String::new()
                } else {
                    format!("{}/", f.dir.to_ascii_lowercase())
                };
                let hit = tree.iter().any(|(p, classes)| {
                    let lower = p.to_ascii_lowercase();
                    let Some(rel) = lower.strip_prefix(&prefix) else {
                        return false;
                    };
                    t.paths.iter().any(|g| {
                        slath_core::secret_scan::glob_match(
                            g.to_ascii_lowercase().as_bytes(),
                            rel.as_bytes(),
                        )
                    }) || t.classes.iter().any(|c| classes.contains(c))
                });
                if !hit {
                    let what = t
                        .paths
                        .first()
                        .cloned()
                        .or_else(|| t.classes.first().map(|c| format!("class {c}")))
                        .unwrap_or_default();
                    out.push(OwnerIssue {
                        path: path.clone(),
                        level: "warning",
                        message: format!("[[files]] {} ({what}) matches no file.", i + 1),
                        owner: None,
                    });
                }
            }
        }
        Ok(out)
    }

    /// What's wrong with naming `n` as an owner, if anything.
    async fn owner_name_issue(
        &self,
        repo: &Repo,
        n: &str,
    ) -> Result<Option<(&'static str, String)>> {
        let unknown = || {
            Some((
                "error",
                format!("\"{n}\" isn't a user or team of the repository's organization."),
            ))
        };
        if let Some((org, team)) = n.split_once('/') {
            if !org.eq_ignore_ascii_case(&repo.namespace) {
                return Ok(unknown());
            }
            let Some((_, _, slath_db::orgs::NamespaceKind::Org(o))) =
                slath_db::orgs::resolve_namespace(&self.pool, org).await?
            else {
                return Ok(unknown());
            };
            return Ok(match slath_db::teams::find(&self.pool, o, team).await? {
                None => unknown(),
                Some(t) if t.members == 0 => {
                    Some(("warning", format!("The team {n} has no members.")))
                }
                Some(_) => None,
            });
        }
        let Some(u) = slath_db::users::get_by_name(&self.pool, n).await? else {
            return Ok(unknown());
        };
        if u.kind == UserKind::Bot {
            return Ok(Some((
                "error",
                format!("{n} is a bot; bots' approvals never count for owners."),
            )));
        }
        if u.state != UserState::Active {
            return Ok(Some(("warning", format!("{n} can't sign in anymore."))));
        }
        let role = self
            .repo_access_by_id(
                &crate::notifications::user_subject(u.id, &u),
                repo.id,
                Action::RepoRead,
            )
            .await
            .ok()
            .and_then(|x| x.ctx.role);
        Ok(if role.is_some_and(|r| r >= Role::Write) {
            None
        } else {
            Some((
                "warning",
                format!("{n} has no write access, so their approval can't count."),
            ))
        })
    }

    /// The default branch's head and its files with their path classes,
    /// at most `limits.path_classes_tree_max_files` of them, and whether
    /// there were more.
    async fn default_tree(
        &self,
        repo: &Repo,
    ) -> Result<Option<(ObjectId, Vec<(String, Vec<String>)>, bool)>> {
        let dir = self.repo_path(repo.id);
        let Ok(name) = RefName::branch(repo.default_branch.as_bytes()) else {
            return Ok(None);
        };
        let Some(head) = slath_git::refs::read(&self.runner, &dir, &name)
            .await
            .map_err(ServiceError::internal)?
        else {
            return Ok(None);
        };
        let mut paths = slath_git::browse::changed_paths(&self.runner, &dir, None, &head)
            .await
            .map_err(ServiceError::internal)?;
        let max = self.config.limits.path_classes_tree_max_files;
        let cut = paths.len() > max;
        paths.truncate(max);
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let tree = paths
            .iter()
            .map(|p| {
                (
                    String::from_utf8_lossy(p).into_owned(),
                    classes.of(p).into_iter().map(str::to_owned).collect(),
                )
            })
            .collect();
        Ok(Some((head, tree, cut)))
    }

    /// The issues of the owner files among `paths` as they are at `head`
    /// (deleted ones have none); empty when none changed.
    pub(crate) async fn changed_owner_file_issues(
        &self,
        repo: &Repo,
        paths: &[String],
        head: &ObjectId,
    ) -> Result<Vec<OwnerIssue>> {
        let changed: Vec<&String> = paths
            .iter()
            .filter(|p| slath_core::owners::dir_of(p).is_some())
            .collect();
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut parsed = Vec::new();
        for p in changed {
            let Some(blob) = self.blob_at(repo.id, head.as_str(), p).await else {
                continue;
            };
            let dir = slath_core::owners::dir_of(p).unwrap_or_default();
            let text = String::from_utf8_lossy(&blob);
            match slath_core::owners::parse(dir, &text) {
                Ok(f) => parsed.push(f),
                Err(message) => out.push(OwnerIssue {
                    path: p.clone(),
                    level: "error",
                    message,
                    owner: None,
                }),
            }
        }
        if !parsed.is_empty() {
            let dir = self.repo_path(repo.id);
            let mut tree = slath_git::browse::changed_paths(&self.runner, &dir, None, head)
                .await
                .map_err(ServiceError::internal)?;
            tree.truncate(self.config.limits.path_classes_tree_max_files);
            let classes = self.path_classes(repo.id, &repo.default_branch).await;
            let tree: Vec<(String, Vec<String>)> = tree
                .iter()
                .map(|p| {
                    (
                        String::from_utf8_lossy(p).into_owned(),
                        classes.of(p).into_iter().map(str::to_owned).collect(),
                    )
                })
                .collect();
            let refs: Vec<&OwnerFile> = parsed.iter().collect();
            out.extend(self.owner_file_issues(repo, &refs, &tree).await?);
        }
        Ok(out)
    }

    /// The Owners page of a repository, for whoever can read it.
    pub async fn repo_owners(&self, subject: &Subject, ns: &str, repo: &str) -> Result<OwnersView> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let Some((head, tree, files_cut)) = self.default_tree(&a.repo).await? else {
            return Ok(OwnersView::default());
        };
        let rules = self.owner_rules(&a.repo).await?;
        let classes = self.path_classes(a.repo.id, &a.repo.default_branch).await;
        let owner_files: Vec<&OwnerFile> = rules.rules.files().collect();
        let mut issues = self.owner_file_issues(&a.repo, &owner_files, &tree).await?;
        for (path, message) in rules.rules.errors() {
            issues.insert(
                0,
                OwnerIssue {
                    path,
                    level: "error",
                    message: message.to_owned(),
                    owner: None,
                },
            );
        }
        let mut files: BTreeMap<String, Vec<OwnerIssue>> = BTreeMap::new();
        for (p, _) in tree
            .iter()
            .filter(|(p, _)| slath_core::owners::dir_of(p).is_some())
        {
            files.entry(p.clone()).or_default();
        }
        for i in &issues {
            files.entry(i.path.clone()).or_default().push(i.clone());
        }
        // Unowned folders, and stale owners from the warnings.
        let mut unowned: BTreeMap<String, usize> = BTreeMap::new();
        for (p, in_classes) in &tree {
            let folded = in_classes
                .iter()
                .any(|c| classes.get(c).is_some_and(|c| c.fold));
            if rules.rules.resolve(p, in_classes, folded) == Resolved::Unowned {
                let folder = p
                    .rsplit_once('/')
                    .map_or("/".to_owned(), |(d, _)| format!("{d}/"));
                *unowned.entry(folder).or_default() += 1;
            }
        }
        let unowned_cut = unowned.len() > UNOWNED_SHOWN;
        let unowned = unowned
            .into_iter()
            .take(UNOWNED_SHOWN)
            .map(|(folder, files)| Unowned { folder, files })
            .collect();
        let mut stale: Vec<Stale> = Vec::new();
        for i in &issues {
            let Some(name) = &i.owner else { continue };
            match stale.iter_mut().find(|s| &s.name == name) {
                Some(s) => s.files.push(i.path.clone()),
                None => stale.push(Stale {
                    name: name.clone(),
                    why: i.message.clone(),
                    files: vec![i.path.clone()],
                }),
            }
        }
        let suggestions = self.owner_suggestions(&a, &rules.rules).await?;
        let mut codeowners = None;
        for f in slath_core::codeowners::FILES {
            if self.blob_at(a.repo.id, head.as_str(), f).await.is_some() {
                codeowners = Some(f.to_owned());
                break;
            }
        }
        Ok(OwnersView {
            files: files.into_iter().collect(),
            unowned,
            unowned_cut,
            files_cut,
            stale,
            suggestions,
            codeowners,
        })
    }

    /// Per top-level folder without an owner file of its own, the people
    /// whose approvals counted on the last merged merge requests that
    /// changed it within 90 days, most first. History, not rules.
    async fn owner_suggestions(&self, a: &RepoAccess, rules: &Rules) -> Result<Vec<Suggestion>> {
        let merged =
            slath_db::merge_requests::recently_merged(&self.pool, a.repo.id, 90, HISTORY_MRS)
                .await?;
        let mut by_folder: BTreeMap<String, HashMap<String, usize>> = BTreeMap::new();
        for m in merged {
            let approvers: Vec<String> = self
                .mr_reviews(&m)
                .await?
                .into_iter()
                .filter(|v| v.review.verdict == "approve" && !v.review.deferred)
                .filter_map(|v| v.review.reviewer)
                .collect();
            if approvers.is_empty() {
                continue;
            }
            let mut folders: Vec<String> = self
                .mr_changed_paths(&m)
                .await?
                .iter()
                .filter_map(|p| {
                    let p = String::from_utf8_lossy(p);
                    p.split_once('/').map(|(top, _)| top.to_owned())
                })
                .collect();
            folders.sort();
            folders.dedup();
            for f in folders
                .into_iter()
                .filter(|f| !rules.files().any(|o| &o.dir == f))
            {
                let counts = by_folder.entry(f).or_default();
                for n in &approvers {
                    *counts.entry(n.clone()).or_default() += 1;
                }
            }
        }
        Ok(by_folder
            .into_iter()
            .map(|(folder, counts)| {
                let mut people: Vec<(String, usize)> = counts.into_iter().collect();
                people.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
                people.truncate(SUGGESTED);
                Suggestion {
                    folder: format!("{folder}/"),
                    people,
                }
            })
            .collect())
    }

    /// Converts the default branch's `CODEOWNERS` into a root
    /// `OWNERS.toml` on a new branch and opens a merge request with it and
    /// the report, as the subject (people with write access, not bots).
    pub async fn propose_owners_from_codeowners(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
    ) -> Result<slath_db::merge_requests::MergeRequest> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoPush)
            .await?;
        let Subject::User { id: me, kind, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        if *kind == UserKind::Bot {
            return Err(ServiceError::Forbidden);
        }
        let dir = self.repo_path(a.repo.id);
        let target =
            RefName::branch(a.repo.default_branch.as_bytes()).map_err(ServiceError::internal)?;
        let head = slath_git::refs::read(&self.runner, &dir, &target)
            .await
            .map_err(ServiceError::internal)?
            .ok_or(ServiceError::NotFound)?;
        let mut source = None;
        for f in slath_core::codeowners::FILES {
            if let Some(b) = self.blob_at(a.repo.id, head.as_str(), f).await {
                source = Some((f, String::from_utf8_lossy(&b).into_owned()));
                break;
            }
        }
        let (file, text) = source.ok_or(ServiceError::NotFound)?;
        let lines = slath_core::codeowners::parse(&text);
        let mut known: HashMap<String, bool> = HashMap::new();
        for l in &lines {
            for o in &l.owners {
                if !known.contains_key(o) && !o.contains('@') {
                    let ok = match self.owner_name_issue(&a.repo, o).await? {
                        None => true,
                        Some((level, _)) => level == "warning",
                    };
                    known.insert(o.clone(), ok);
                }
            }
        }
        let c =
            slath_core::codeowners::convert(&lines, &|n| known.get(n).copied().unwrap_or(false));
        if c.tables == 0 {
            return Err(ServiceError::invalid(
                "codeowners",
                "empty",
                format!("No line of {file} converts to an owner file."),
            ));
        }
        let replaced = self
            .blob_at(a.repo.id, head.as_str(), slath_core::owners::FILE)
            .await
            .is_some();
        let tree = merge::set_file(
            &self.runner,
            &dir,
            &head,
            slath_core::owners::FILE.as_bytes(),
            c.toml.clone().into_bytes(),
        )
        .await
        .map_err(ServiceError::internal)?
        .ok_or_else(|| {
            ServiceError::conflict("Something other than a file is at OWNERS.toml.".into())
        })?;
        let who = self.identity_of(*me).await?;
        let message = format!("Propose owner files from {file}");
        let commit = merge::new_commit(
            &tree,
            std::slice::from_ref(&head),
            &who,
            &who,
            None,
            &message,
        );
        let new = merge::write_commit(&self.runner, &dir, &commit)
            .await
            .map_err(ServiceError::internal)?;
        // A branch of its own, numbered while one exists; never one that
        // branch protection covers.
        let rules = slath_db::protections::list(&self.pool, a.repo.id).await?;
        let mut branch = None;
        for k in 1..=20 {
            let name = if k == 1 {
                "slath/owners-from-codeowners".to_owned()
            } else {
                format!("slath/owners-from-codeowners-{k}")
            };
            if crate::protections::effective(&rules, name.as_bytes()).protected {
                return Err(ServiceError::conflict(format!(
                    "Branch protection covers {name}, where the proposal would go."
                )));
            }
            let r = RefName::branch(name.as_bytes()).map_err(ServiceError::internal)?;
            if slath_git::refs::update_cas(&self.runner, &dir, &r, Some(&new), None)
                .await
                .is_ok()
            {
                branch = Some(name);
                break;
            }
        }
        let branch = branch
            .ok_or_else(|| ServiceError::conflict("Too many proposal branches exist.".into()))?;
        let mut report = format!(
            "Owner files converted from `{file}` on `{}`. Review them before merging: Slath reads only `OWNERS.toml`, never `CODEOWNERS`.\n",
            a.repo.default_branch
        );
        if replaced {
            report.push_str("\nThis replaces the existing root `OWNERS.toml`.\n");
        }
        report.push_str("\n**What doesn't convert exactly**\n\n");
        for n in &c.notes {
            match n.line {
                Some(l) => report.push_str(&format!("- Line {l}: {}\n", n.message)),
                None => report.push_str(&format!("- {}\n", n.message)),
            }
        }
        let opened = self
            .create_mr(
                subject,
                ns,
                repo,
                &NewMr {
                    source_branch: branch.clone(),
                    target_branch: a.repo.default_branch.clone(),
                    title: message,
                    description: report,
                    ..NewMr::default()
                },
            )
            .await;
        let opened = match opened {
            Ok(o) => o,
            Err(e) => {
                if let Ok(r) = RefName::branch(branch.as_bytes()) {
                    let _ =
                        slath_git::refs::update_cas(&self.runner, &dir, &r, None, Some(&new)).await;
                }
                return Err(e);
            }
        };
        self.audit(
            subject,
            "repo.owners_proposed",
            crate::audit::Target::repo(*a.repo.id.as_uuid()),
            serde_json::json!({"from": file, "number": opened.number, "tables": c.tables, "notes": c.notes.len()}),
        )
        .await;
        Ok(opened)
    }
}
