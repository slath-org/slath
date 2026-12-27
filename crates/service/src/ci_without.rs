// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The tests of a merge request without its change: a job that says so runs
//! again on the code before it, with only the tests, and has to fail there.

use slath_ci::start::File;
use slath_db::merge_requests::Revision;
use slath_db::repos::Repo;
use slath_git::ObjectId;
use slath_git::browse::{ChangedFile, changed_files};

use crate::Services;
use crate::error::{Result, ServiceError};

/// Whether a workflow may ask for the changed tests. Finding them costs
/// time, so it's only done for those.
pub(crate) fn asks_for_tests(files: &[File]) -> bool {
    let words = ["fails-without-change", "changed_tests"];
    let asks = |text: &String| words.iter().any(|word| text.contains(word));
    files.iter().any(|file| file.text.as_ref().is_ok_and(asks))
}

impl Services {
    /// The test files that a revision adds or changes, as its head has
    /// them. None if nobody can tell what it changes.
    pub(crate) async fn changed_tests(
        &self,
        repo: &Repo,
        revision: &Revision,
    ) -> Result<Option<Vec<ChangedFile>>> {
        let Some(base) = &revision.merge_base_oid else {
            return Ok(None);
        };
        let base = ObjectId::parse(base).map_err(ServiceError::internal)?;
        let head = ObjectId::parse(&revision.head_oid).map_err(ServiceError::internal)?;
        let dir = self.repo_path(repo.id);
        let files = changed_files(&self.runner, &dir, Some(&base), &head).await;
        let classes = self.path_classes(repo.id, &repo.default_branch).await;
        let mut files = files.map_err(ServiceError::internal)?;
        files.retain(|file| !file.is_deleted() && classes.is_test(&file.path));
        for file in &mut files {
            // Code that became a test stays where the rest expects it.
            file.renamed_from.take_if(|from| !classes.is_test(from));
        }
        Ok(Some(files))
    }

    /// What workflows read as `slath.changed_tests`: none if there are more
    /// than anyone would put into a command.
    pub(crate) fn names_of_tests(&self, files: &[ChangedFile]) -> Vec<String> {
        if files.len() > self.config.limits.ci_changed_tests {
            return Vec::new();
        }
        let name = |file: &ChangedFile| String::from_utf8_lossy(&file.path).into_owned();
        files.iter().map(name).collect()
    }
}
