// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI workflows: checking them before they're committed. Only what the
//! files say is read; nothing in them runs.

use std::sync::Arc;

use slath_core::authz::{Action, Subject};
use slath_workflow::{MAX_FILES, Options, Problem, parse};

use crate::Services;
use crate::error::{Result, ServiceError};

/// The problems of one workflow file, in the order of the file.
#[derive(Debug)]
pub struct CheckedWorkflow {
    pub path: String,
    pub problems: Vec<Problem>,
}

impl Services {
    /// How this instance reads workflows.
    pub(crate) fn workflow_options(&self) -> Options {
        let mut options = Options::default();
        let more = self.config.ci.script_inputs.iter();
        let more = more.flat_map(|(action, inputs)| {
            inputs.iter().map(|input| (action.clone(), input.clone()))
        });
        options.script_inputs.extend(more);
        options
    }

    /// Checks workflow files as given, by path and text, with the
    /// instance's settings. For anyone signed in who can read the
    /// repository; nothing is stored.
    pub async fn check_workflows(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        files: Vec<(String, String)>,
    ) -> Result<Vec<CheckedWorkflow>> {
        self.repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        if matches!(subject, Subject::Anonymous) {
            return Err(ServiceError::Unauthenticated);
        }
        if files.is_empty() {
            return Err(ServiceError::invalid(
                "files",
                "required",
                "Name at least one workflow file.",
            ));
        }
        if files.len() > MAX_FILES {
            return Err(ServiceError::invalid(
                "files",
                "too_many",
                format!("Check at most {MAX_FILES} files at once."),
            ));
        }
        let options = Arc::new(self.workflow_options());
        let mut checked = Vec::with_capacity(files.len());
        // Off the threads that serve requests, and one file at a time, so
        // that many large ones don't keep other people's pages waiting.
        for (path, text) in files {
            let options = Arc::clone(&options);
            let check = move || parse(&text, &options).problems;
            let problems = self.render_document(check).await?;
            checked.push(CheckedWorkflow { path, problems });
        }
        Ok(checked)
    }
}
