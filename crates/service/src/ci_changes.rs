// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a merge request changes in CI, as its files say it. Nothing of a
//! repository runs for it, and nobody learns which secrets exist.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use slath_ci::difference::difference;
pub use slath_ci::difference::{Change, JobDifference, Side, Trigger, WorkflowDifference};
use slath_core::authz::Subject;
use slath_core::ids::RepoId;
use slath_db::merge_requests::{self as mrs, MergeRequest};
use slath_git::ObjectId;
pub use slath_workflow::settings::{Access, Permissions};
use tokio::sync::Semaphore;

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::workflow_files::{Chosen, chosen, read};

/// The workflows that aren't the same in two commits.
#[derive(Debug, Default)]
pub struct Changes {
    /// None if the merge request shares no commit with its target.
    pub before: Option<ObjectId>,
    /// None before the first revision.
    pub after: Option<ObjectId>,
    pub workflows: Vec<WorkflowDifference>,
}

/// What was compared: the commits, and whether files for GitHub count.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Compared {
    repo: RepoId,
    before: Option<ObjectId>,
    after: ObjectId,
    with_github: bool,
}

/// Comparisons of commits, which never change.
pub struct ChangesCache {
    entries: Mutex<HashMap<Compared, Arc<Changes>>>,
    /// Anybody may propose large workflows and look at them often, so only
    /// a few are compared at once.
    turns: Semaphore,
}

/// Comparisons kept per instance. Each takes about 1 MiB at most.
const CACHE_ENTRIES: usize = 100;

impl Default for ChangesCache {
    fn default() -> Self {
        Self {
            entries: Mutex::default(),
            turns: Semaphore::new(2),
        }
    }
}

impl ChangesCache {
    fn get(&self, compared: &Compared) -> Option<Arc<Changes>> {
        self.entries.lock().ok()?.get(compared).cloned()
    }
}

impl Services {
    /// What a merge request changes in CI, for whoever may read it.
    pub async fn mr_ci_changes(
        &self,
        subject: &Subject,
        (ns, repo, number): (&str, &str, i32),
    ) -> Result<Arc<Changes>> {
        let (_, m) = self.mr(subject, ns, repo, number).await?;
        self.ci_changes(&m).await
    }

    /// What the current revision changes in CI since it left the target.
    /// The caller has checked that the merge request may be read.
    pub async fn ci_changes(&self, m: &MergeRequest) -> Result<Arc<Changes>> {
        let revision = mrs::revisions(&self.pool, m.id).await?.pop();
        let Some(revision) = revision else {
            return Ok(Arc::default());
        };
        let parse = |oid: &str| ObjectId::parse(oid).map_err(ServiceError::internal);
        let compared = Compared {
            repo: m.repo_id,
            before: revision.merge_base_oid.as_deref().map(parse).transpose()?,
            // A prefix that lands has a head of its own.
            after: parse(m.head_oid.as_deref().unwrap_or(&revision.head_oid))?,
            with_github: slath_db::ci_settings::reads_github_workflows(&self.pool, m.repo_id)
                .await?,
        };
        let cache = &self.changes_cache;
        if let Some(known) = cache.get(&compared) {
            return Ok(known);
        }
        let _turn = cache
            .turns
            .acquire()
            .await
            .map_err(ServiceError::internal)?;
        // Somebody else may have asked for the same meanwhile.
        if let Some(known) = cache.get(&compared) {
            return Ok(known);
        }
        let changes = Arc::new(Changes {
            workflows: self.compare_workflows(&compared).await?,
            before: compared.before.clone(),
            after: Some(compared.after.clone()),
        });
        if let Ok(mut entries) = cache.entries.lock() {
            if entries.len() >= CACHE_ENTRIES {
                entries.clear();
            }
            entries.insert(compared, changes.clone());
        }
        Ok(changes)
    }

    async fn compare_workflows(&self, compared: &Compared) -> Result<Vec<WorkflowDifference>> {
        let mut reader = self.object_reader(compared.repo).await?;
        let with_github = compared.with_github;
        let old = match &compared.before {
            Some(commit) => chosen(&mut reader, commit, with_github).await?,
            None => Vec::new(),
        };
        let new = chosen(&mut reader, &compared.after, with_github).await?;
        if old == new {
            return Ok(Vec::new());
        }
        // Files that stay the same needn't be read.
        let without = |of: &[Chosen], other: &[Chosen]| -> Vec<Chosen> {
            let differs = of.iter().filter(|file| !other.contains(file));
            differs.cloned().collect()
        };
        let before = read(&mut reader, without(&old, &new)).await?;
        let after = read(&mut reader, without(&new, &old)).await?;
        let options = self.workflow_options();
        let compare = move || difference(&before, &after, &options);
        tokio::task::spawn_blocking(compare)
            .await
            .map_err(ServiceError::internal)
    }
}
