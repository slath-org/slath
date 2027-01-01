// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What new issues and merge requests start from: templates in the
//! repository, as they are on its default branch. They're read once per
//! head of it, and nothing is stored.

pub mod read;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use slath_core::authz::{Action, Subject};
use slath_core::ids::RepoId;
use slath_db::labels::Label;
use slath_db::repos::Repo;
use slath_git::args::RefName;
use slath_git::object::Blob;
use slath_git::{ObjectId, ObjectReader, browse};
use uuid::Uuid;

pub use read::{ContactLink, IssueConfig, IssueTemplate, LinkTo, Mistake};

use crate::Services;
use crate::attachments::percent_encode;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

const DIRECTORY: &str = ".slath/issue_templates";
const CONFIG: &str = ".slath/issue_templates/config.yml";
/// The template for descriptions of merge requests.
pub const MERGE_REQUEST: &str = ".slath/merge_request_template.md";

/// Heads kept per instance, and how much text one of them may have to be
/// kept.
const CACHE_ENTRIES: usize = 64;
const CACHE_BYTES: usize = 256 * 1024;

/// Templates by repository and head of its default branch. What a head has
/// never changes.
#[derive(Default)]
pub struct TemplatesCache {
    entries: Mutex<HashMap<(RepoId, String), Arc<Templates>>>,
}

/// The templates of one head.
#[derive(Debug, Default)]
pub struct Templates {
    pub issues: Vec<IssueTemplate>,
    pub config: IssueConfig,
    pub merge_request: Option<String>,
    mistakes: Vec<Mistake>,
}

impl Templates {
    #[must_use]
    pub fn issue(&self, id: &str) -> Option<&IssueTemplate> {
        self.issues.iter().find(|template| template.id == id)
    }

    /// Whether a blank issue is offered. It always is if there's nothing
    /// else, so that a mistake in a file doesn't keep anyone from
    /// reporting something.
    #[must_use]
    pub fn offers_blank(&self) -> bool {
        self.config.allows_blank || self.issues.is_empty()
    }

    fn bytes(&self) -> usize {
        let issues = self.issues.iter().map(|template| template.body.len());
        issues.sum::<usize>() + self.merge_request.as_ref().map_or(0, String::len)
    }

    fn unusable(&mut self, file: &str, message: String) {
        self.mistakes.push(Mistake {
            file: file.to_owned(),
            line: None,
            message,
            is_fatal: true,
        });
    }
}

impl LinkTo {
    /// The address that a page of the repository links to.
    #[must_use]
    pub fn href(&self, repo: &Repo) -> String {
        match self {
            Self::Address(address) => address.clone(),
            Self::File(path) => file_href(repo, path),
        }
    }
}

impl Mistake {
    /// The place in the file, for a link.
    #[must_use]
    pub fn href(&self, repo: &Repo) -> String {
        let line = self.line.map(|line| format!("#L{line}"));
        file_href(repo, &self.file) + &line.unwrap_or_default()
    }
}

/// The page of a file on the default branch.
fn file_href(repo: &Repo, path: &str) -> String {
    let encoded = |text: &str| -> String {
        let parts: Vec<_> = text.split('/').map(percent_encode).collect();
        parts.join("/")
    };
    let branch = encoded(&repo.default_branch);
    let (ns, name) = (&repo.namespace, &repo.name);
    format!("/{ns}/{name}/blob/{branch}/{}", encoded(path))
}

/// What a template gives an issue besides its text.
#[derive(Debug, Default)]
pub struct StartsWith {
    pub labels: Vec<Label>,
    pub assignees: Vec<String>,
}

impl Services {
    /// The templates of a repository.
    pub async fn templates(&self, a: &RepoAccess) -> Result<Arc<Templates>> {
        self.templates_of(&a.repo).await
    }

    async fn templates_of(&self, repo: &Repo) -> Result<Arc<Templates>> {
        let Ok(name) = RefName::branch(repo.default_branch.as_bytes()) else {
            return Ok(Arc::default());
        };
        let head = slath_git::refs::read(&self.runner, &self.repo_path(repo.id), &name).await;
        let Some(head) = head.map_err(ServiceError::internal)? else {
            return Ok(Arc::default());
        };
        let key = (repo.id, head.as_str().to_owned());
        let cache = &self.templates_cache.entries;
        if let Some(hit) = cache.lock().ok().and_then(|e| e.get(&key).cloned()) {
            return Ok(hit);
        }
        let found = Arc::new(self.read_templates(repo.id, &head).await?);
        if found.bytes() <= CACHE_BYTES
            && let Ok(mut entries) = cache.lock()
        {
            if entries.len() >= CACHE_ENTRIES {
                entries.clear();
            }
            entries.insert(key, found.clone());
        }
        Ok(found)
    }

    async fn read_templates(&self, repo: RepoId, head: &ObjectId) -> Result<Templates> {
        let mut reader = self.object_reader(repo).await?;
        let files = browse::files_in(&mut reader, head, ".slath").await;
        let mut files = files.map_err(ServiceError::internal)?;
        files.retain(|(path, _)| path == MERGE_REQUEST);
        let more = browse::files_in(&mut reader, head, DIRECTORY).await;
        files.extend(more.map_err(ServiceError::internal)?);
        files.sort();
        let mut found = Templates::default();
        let mut issues = 0;
        for (path, blob) in &files {
            let name = path.rsplit('/').next().unwrap_or_default();
            if path != MERGE_REQUEST && path != CONFIG {
                if name.ends_with(".yml") || name.ends_with(".yaml") {
                    let message = "Issue forms aren’t supported. Use a Markdown file.";
                    found.unusable(path, message.to_owned());
                    continue;
                }
                if !name.ends_with(".md") {
                    continue;
                }
                issues += 1;
                let most = self.config.limits.issue_templates;
                if issues > most {
                    let message = format!("Only the first {most} templates are used.");
                    found.unusable(path, message);
                    break;
                }
            }
            let text = match self.template_text(&mut reader, blob).await? {
                Ok(text) => text,
                Err(message) => {
                    found.unusable(path, message);
                    continue;
                }
            };
            if path == MERGE_REQUEST {
                found.merge_request = Some(text);
            } else if path == CONFIG {
                let (config, mistakes) = read::config(path, &text);
                found.config = config;
                found.mistakes.extend(mistakes);
            } else {
                let id = name.trim_end_matches(".md");
                let (template, mistakes) = read::template(path, id, &text);
                found.issues.extend(template);
                found.mistakes.extend(mistakes);
            }
        }
        Ok(found)
    }

    /// The text of a file, or why it can't be used.
    async fn template_text(
        &self,
        reader: &mut ObjectReader,
        blob: &ObjectId,
    ) -> Result<std::result::Result<String, String>> {
        let most = self.config.limits.text_max_bytes;
        let read = reader.read_blob(blob, most.as_usize()).await;
        Ok(match read.map_err(ServiceError::internal)? {
            Blob::Data(data) => {
                String::from_utf8(data).map_err(|_| "The file isn’t UTF-8 text.".to_owned())
            }
            Blob::TooLarge { .. } => Err(format!(
                "The file is larger than {}.",
                crate::push::human_bytes(most.0)
            )),
        })
    }

    /// What's wrong with the files, for those who can correct them.
    pub async fn template_mistakes(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        found: &Templates,
    ) -> Result<Vec<Mistake>> {
        if !a.can(subject, Action::RepoPush) {
            return Ok(Vec::new());
        }
        let mut mistakes = found.mistakes.clone();
        let named = found.issues.iter().flat_map(|t| t.labels.iter().cloned());
        let named: Vec<String> = named.collect();
        let known = slath_db::labels::labels_by_name(&self.pool, a.repo.id, &named).await?;
        let is_known = |name: &str| {
            let name = name.to_lowercase();
            known.iter().any(|label| label.name.to_lowercase() == name)
        };
        for template in &found.issues {
            for label in template.labels.iter().filter(|label| !is_known(label)) {
                mistakes.push(Mistake {
                    file: format!("{DIRECTORY}/{}.md", template.id),
                    line: None,
                    message: format!("There’s no label `{label}`."),
                    is_fatal: false,
                });
            }
        }
        Ok(mistakes)
    }

    /// The labels and assignees that a template gives an issue of this
    /// author: those that exist, if the author could set them.
    pub async fn template_starts_with(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        template: &IssueTemplate,
    ) -> Result<StartsWith> {
        if !a.can(subject, Action::IssueTriage) {
            return Ok(StartsWith::default());
        }
        let labels = &template.labels;
        let labels = slath_db::labels::labels_by_name(&self.pool, a.repo.id, labels).await?;
        let mut assignees = Vec::new();
        for name in template.assignees.iter().take(crate::labels::MAX_ASSIGNEES) {
            let name = name.trim_start_matches('@');
            let one = [name.to_owned()];
            if self.readers(a, "assignees", &one).await.is_ok() {
                assignees.extend(one);
            }
        }
        Ok(StartsWith { labels, assignees })
    }

    /// The template with this ID, for an issue that's being opened.
    pub(crate) async fn known_template(&self, a: &RepoAccess, id: &str) -> Result<IssueTemplate> {
        let found = self.templates_of(&a.repo).await?;
        found.issue(id).cloned().ok_or_else(|| {
            let why = "The default branch has no template with this ID.";
            ServiceError::invalid("template", "not_found", why)
        })
    }

    /// Gives a new issue what its template has besides the text.
    pub(crate) async fn start_from_template(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        (id, number): (Uuid, i32),
        template: &IssueTemplate,
    ) -> Result<()> {
        let with = self.template_starts_with(subject, a, template).await?;
        self.add_labels(subject, a, id, &with.labels).await?;
        if !with.assignees.is_empty() {
            let (ns, repo) = (&a.repo.namespace, &a.repo.name);
            self.set_issue_assignees(subject, ns, repo, number, &with.assignees)
                .await?;
        }
        Ok(())
    }
}
