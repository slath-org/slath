// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Projects inside a repository: named directories from
//! `.slath/projects.toml` and the workspace manifests of the default
//! branch, read once per default-branch head (nothing is stored), and the
//! views that list them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_core::projects::{Detected, FILE, Issue, Project, Projects, Tree};
use slath_db::repos::Repo;
use slath_git::args::RefName;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::readiness::Readiness;

/// Projects by repository and default-branch head; heads never change
/// what they name, so an entry never goes stale.
#[derive(Default)]
pub struct ProjectsCache {
    entries: Mutex<HashMap<(RepoId, String), Arc<Loaded>>>,
}

/// Heads kept per instance.
const CACHE_ENTRIES: usize = 64;

/// The projects of one default-branch head.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub projects: Projects,
    /// Whether the head has `.slath/projects.toml`.
    pub has_file: bool,
}

/// One project as the Projects page shows it.
#[derive(Debug, Clone)]
pub struct ProjectView {
    pub project: Project,
    /// The owners of its root's directory in the owner files.
    pub owners: Vec<String>,
}

/// What the Projects page shows.
#[derive(Debug, Clone, Default)]
pub struct ProjectsView {
    pub projects: Vec<ProjectView>,
    pub errors: Vec<Issue>,
    pub notices: Vec<Issue>,
    pub has_file: bool,
}

impl Services {
    /// The projects of `repo`'s default branch, read once per head; none
    /// for an empty repository.
    pub(crate) async fn projects_of(&self, repo: &Repo) -> Result<Arc<Loaded>> {
        self.projects_at(repo.id, &repo.default_branch).await
    }

    /// The projects of `repo` whose default branch is `default_branch`.
    pub(crate) async fn projects_at(
        &self,
        repo: RepoId,
        default_branch: &str,
    ) -> Result<Arc<Loaded>> {
        let dir = self.repo_path(repo);
        let Ok(name) = RefName::branch(default_branch.as_bytes()) else {
            return Ok(Arc::default());
        };
        let Some(head) = slath_git::refs::read(&self.runner, &dir, &name)
            .await
            .map_err(ServiceError::internal)?
        else {
            return Ok(Arc::default());
        };
        let key = (repo, head.as_str().to_owned());
        if let Some(hit) = self
            .projects_cache
            .entries
            .lock()
            .ok()
            .and_then(|e| e.get(&key).cloned())
        {
            return Ok(hit);
        }
        let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8_lossy(&b).into_owned());
        let file = text(self.blob_at(repo, head.as_str(), FILE).await);
        let mut workspaces = Vec::new();
        for kind in Detected::ALL {
            if let Some(t) = text(
                self.blob_at(repo, head.as_str(), kind.workspace_file())
                    .await,
            ) {
                workspaces.push((kind, t));
            }
        }
        // The tree is listed only when something needs it: members of a
        // workspace, or the file's roots.
        let mut files = Vec::new();
        let mut cut = false;
        if file.is_some() || !workspaces.is_empty() {
            files = slath_git::browse::tree_files(&self.runner, &dir, &head)
                .await
                .map_err(ServiceError::internal)?
                .into_iter()
                .map(|f| f.path)
                .collect();
            let max = self.config.limits.path_classes_tree_max_files;
            cut = files.len() > max;
            files.truncate(max);
        }
        let projects = Projects::build(
            file.as_deref(),
            &Tree {
                workspaces: workspaces.iter().map(|(k, t)| (*k, t.as_str())).collect(),
                files: &files,
                cut,
            },
        );
        let loaded = Arc::new(Loaded {
            projects,
            has_file: file.is_some(),
        });
        if let Ok(mut e) = self.projects_cache.entries.lock() {
            if e.len() >= CACHE_ENTRIES {
                e.clear();
            }
            e.insert(key, loaded.clone());
        }
        Ok(loaded)
    }

    /// The Projects page of a repository, for whoever can read it.
    pub async fn repo_projects(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
    ) -> Result<ProjectsView> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        self.projects_view(&a.repo).await
    }

    /// Whether a readable repository has projects to show: one in effect,
    /// or the file (whose errors then need showing). Failures count as none.
    pub async fn repo_has_projects(&self, a: &crate::repos::RepoAccess) -> bool {
        self.projects_of(&a.repo)
            .await
            .is_ok_and(|l| l.has_file || !l.projects.projects().is_empty())
    }

    /// The projects of `repo` with their owners, and labels that aren't
    /// the repository's as notices.
    pub(crate) async fn projects_view(&self, repo: &Repo) -> Result<ProjectsView> {
        let loaded = self.projects_of(repo).await?;
        let rules = self.owner_rules(repo).await?;
        let labels = slath_db::labels::labels(&self.pool, repo.id).await?;
        let mut notices = loaded.projects.notices().to_vec();
        let projects = loaded
            .projects
            .projects()
            .iter()
            .map(|p| {
                let mut project = p.clone();
                project.labels.retain(|l| {
                    let known = labels.iter().any(|x| x.name == *l);
                    if !known {
                        notices.push(Issue {
                            project: Some(p.name.clone()),
                            message: format!(
                                "The label {l} isn't one of the repository's; it's left out."
                            ),
                        });
                    }
                    known
                });
                ProjectView {
                    owners: if rules.too_many {
                        Vec::new()
                    } else {
                        rules.rules.directory_owners(&p.root)
                    },
                    project,
                }
            })
            .collect();
        Ok(ProjectsView {
            projects,
            errors: loaded.projects.errors().to_vec(),
            notices,
            has_file: loaded.has_file,
        })
    }
}

/// What's open in each project of a repository, for the Projects tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProjectCounts {
    /// Open merge requests whose current revision touches it, by readiness.
    pub merge_requests: ReadinessCounts,
    /// Open issues naming it.
    pub issues: i64,
}

impl Services {
    /// What's open in each of `names`, in the same order: merge requests
    /// as the filtered lists count them (by the folders their current
    /// revision changes), issues by the name they store.
    pub async fn project_counts(
        &self,
        a: &crate::repos::RepoAccess,
        names: &[String],
    ) -> Result<Vec<ProjectCounts>> {
        let loaded = self.projects_of(&a.repo).await?;
        // As the open list does: outdated readiness first, a few at most.
        let open = slath_db::issues::Filter {
            state: Some("open".to_owned()),
            ..Default::default()
        };
        self.refresh_readiness(a, &open, &Default::default())
            .await?;
        let mrs = slath_db::merge_requests::open_tones_and_dirs(&self.pool, a.repo.id).await?;
        let issues: HashMap<String, i64> =
            if slath_db::repos::issues_enabled(&self.pool, a.repo.id).await? {
                slath_db::issues::open_by_project(&self.pool, a.repo.id)
                    .await?
                    .into_iter()
                    .collect()
            } else {
                HashMap::new()
            };
        Ok(names
            .iter()
            .map(|name| {
                let mut c = ProjectCounts {
                    issues: issues.get(name).copied().unwrap_or(0),
                    ..ProjectCounts::default()
                };
                if let Some(p) = loaded.projects.get(name) {
                    for (tone, dirs) in &mrs {
                        if dirs
                            .as_deref()
                            .is_some_and(|d| slath_core::projects::dirs_touch(d, &p.root))
                        {
                            c.merge_requests.add(tone.as_deref(), 1);
                        }
                    }
                }
                c
            })
            .collect())
    }
}

/// What a project's page shows besides the project.
#[derive(Debug, Clone)]
pub struct ProjectPage {
    pub view: ProjectView,
    pub default_branch: String,
    /// The newest commits of the default branch that touch its root.
    pub commits: Vec<slath_git::browse::LogEntry>,
    /// The README of its root: its file name and bytes.
    pub readme: Option<(String, Vec<u8>)>,
    /// Its open merge requests and issues.
    pub work: ProjectWork,
    /// Whether the viewer watches it; `None` for viewers without an
    /// account.
    pub watching: Option<bool>,
}

/// Open merge requests by the tone of their readiness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadinessCounts {
    pub ready: i64,
    pub blocking: i64,
    pub waiting: i64,
    /// Not computed yet.
    pub unknown: i64,
}

impl ReadinessCounts {
    pub fn total(&self) -> i64 {
        self.ready + self.blocking + self.waiting + self.unknown
    }

    /// Counts `n` merge requests of readiness tone `tone` (`None`: not
    /// computed yet).
    pub fn add(&mut self, tone: Option<&str>, n: i64) {
        match tone {
            Some("done") => self.ready += n,
            Some("blocking") => self.blocking += n,
            Some("waiting") => self.waiting += n,
            _ => self.unknown += n,
        }
    }
}

/// The open work of a project: merge requests whose current revision
/// touches it and issues that name it, the first of each.
#[derive(Debug, Clone, Default)]
pub struct ProjectWork {
    /// In the merge request list's order: by readiness, newest first.
    pub merge_requests: Vec<(slath_db::merge_requests::MergeRequest, Option<Readiness>)>,
    /// All of them, by readiness.
    pub readiness: ReadinessCounts,
    /// Newest first; `None` while the repository's issues are off.
    pub issues: Option<Vec<slath_db::issues::Issue>>,
    pub open_issues: i64,
}

/// Merge requests and issues a project's page lists.
const PAGE_ITEMS: i64 = 10;

/// Commits a project's page lists.
const PAGE_COMMITS: usize = 10;

/// README names looked for in a project's root, in this order.
const README_NAMES: [&str; 4] = ["README.md", "README", "README.txt", "readme.md"];

impl Services {
    /// A project's page, for whoever can read the repository; 404 for a
    /// name that isn't a project now.
    pub async fn repo_project(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        name: &str,
    ) -> Result<ProjectPage> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let view = self
            .projects_view(&a.repo)
            .await?
            .projects
            .into_iter()
            .find(|p| p.project.name == name)
            .ok_or(ServiceError::NotFound)?;
        let dir = self.repo_path(a.repo.id);
        let branch = RefName::branch(a.repo.default_branch.as_bytes())
            .map_err(|_| ServiceError::NotFound)?;
        let mut commits = Vec::new();
        let mut readme = None;
        if let Some(head) = slath_git::refs::read(&self.runner, &dir, &branch)
            .await
            .map_err(ServiceError::internal)?
        {
            let path = slath_git::args::RepoPath::parse(view.project.root.as_bytes())
                .map_err(ServiceError::internal)?;
            commits = slath_git::browse::log(&self.runner, &dir, &head, &path, 0, PAGE_COMMITS)
                .await
                .map_err(ServiceError::internal)?;
            for n in README_NAMES {
                let p = format!("{}/{n}", view.project.root);
                if let Some(b) = self.blob_at(a.repo.id, head.as_str(), &p).await {
                    readme = Some((n.to_owned(), b));
                    break;
                }
            }
        }
        let work = self.project_work(subject, &a, &view.project.name).await?;
        let watching = match subject {
            Subject::User { id, .. } => Some(
                slath_db::notifications::watches_project(
                    &self.pool,
                    *id,
                    a.repo.id,
                    &view.project.name,
                )
                .await?,
            ),
            _ => None,
        };
        Ok(ProjectPage {
            watching,
            view,
            default_branch: a.repo.default_branch.clone(),
            commits,
            readme,
            work,
        })
    }

    /// The open merge requests touching project `name` and the open issues
    /// naming it, as the lists filtered by it show them.
    async fn project_work(
        &self,
        subject: &Subject,
        a: &crate::repos::RepoAccess,
        name: &str,
    ) -> Result<ProjectWork> {
        let (ns, repo) = (a.repo.namespace.as_str(), a.repo.name.as_str());
        let filter = crate::labels::FilterInput {
            state: Some("open".to_owned()),
            project: Some(name.to_owned()),
            ..Default::default()
        };
        let page = self
            .mr_list_page(
                subject,
                ns,
                repo,
                &filter,
                crate::readiness::View::All,
                (0, PAGE_ITEMS),
            )
            .await?;
        let mut readiness = ReadinessCounts::default();
        for (key, n) in page.groups.unwrap_or_default() {
            readiness.add(key.as_ref().map(|(t, _)| t.as_str()), n);
        }
        // Counted apart from the groups: what they miss isn't computed.
        readiness.unknown += (page.counts.0 - readiness.total()).max(0);
        let (issues, open_issues) = match self
            .issue_list(subject, ns, repo, &filter, 0, PAGE_ITEMS)
            .await
        {
            Ok((_, items, (open, _))) => (Some(items), open),
            Err(ServiceError::NotFound) => (None, 0),
            Err(e) => return Err(e),
        };
        Ok(ProjectWork {
            merge_requests: page.items,
            readiness,
            issues,
            open_issues,
        })
    }
}

impl Services {
    /// The folders `base..head` changes (from the empty tree without a
    /// base), for recording with a revision; `None` when Git can't say.
    pub(crate) async fn changed_dirs(
        &self,
        dir: &std::path::Path,
        base: Option<&slath_git::ObjectId>,
        head: &slath_git::ObjectId,
    ) -> Option<Vec<String>> {
        match slath_git::browse::changed_paths(&self.runner, dir, base, head).await {
            Ok(paths) => {
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect();
                Some(slath_core::projects::dirs(paths.iter().map(String::as_str)))
            }
            Err(e) => {
                tracing::warn!(error = %e, "reading the folders a revision changes failed");
                None
            }
        }
    }
}

impl Services {
    /// What a merge request list's project filter matches: the project's
    /// root in lowercase, `Some("")` (nothing) for a name that isn't a
    /// project now, `None` without a filter.
    pub(crate) async fn project_filter(
        &self,
        a: &crate::repos::RepoAccess,
        name: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(None);
        };
        let loaded = self.projects_of(&a.repo).await?;
        Ok(Some(
            loaded
                .projects
                .get(name)
                .map(|p| p.root.to_ascii_lowercase())
                .unwrap_or_default(),
        ))
    }

    /// The names of a readable repository's projects, for filter fields;
    /// none when they can't be read.
    pub async fn project_names(&self, a: &crate::repos::RepoAccess) -> Vec<String> {
        self.projects_of(&a.repo).await.map_or_else(
            |_| Vec::new(),
            |l| {
                l.projects
                    .projects()
                    .iter()
                    .map(|p| p.name.clone())
                    .collect()
            },
        )
    }

    /// Whether the background migration that records the folders of older
    /// revisions is still running, so project filters may miss merge
    /// requests.
    pub async fn project_filters_computing(&self) -> bool {
        !self
            .background_migration_done(crate::bgmigrations::REVISION_DIRS)
            .await
            .unwrap_or(false)
    }
}

impl Services {
    /// Starts (`state` `watching`) or stops (`default`) the subject
    /// watching project `name` of a repository they can read: they then
    /// hear, as watchers of the repository do, of merge requests touching
    /// it and issues naming it. Starting needs a project of the default
    /// branch now (404 otherwise); stopping works for any name, so a watch
    /// outliving its project can end. Another state is 422 `state`, after
    /// the checks of who may ask.
    pub async fn set_project_watch(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        name: &str,
        state: &str,
    ) -> Result<()> {
        let user = crate::tokens::user_with_scope(subject, slath_core::authz::Scope::UserWrite)?;
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let watching = match state {
            "watching" => true,
            "default" => false,
            _ => {
                return Err(ServiceError::invalid(
                    "state",
                    "unknown",
                    "Use watching, or stop watching.",
                ));
            }
        };
        if watching
            && self
                .projects_of(&a.repo)
                .await?
                .projects
                .get(name)
                .is_none()
        {
            return Err(ServiceError::NotFound);
        }
        slath_db::notifications::set_project_watch(&self.pool, user, a.repo.id, name, watching)
            .await?;
        Ok(())
    }
}
