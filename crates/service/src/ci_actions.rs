// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the actions are that CI jobs use from other repositories. They all
//! come from this instance: from its action sources, or from the repository
//! with exactly the name that the workflow says.

use slath_core::authz::{Action, Subject};
use slath_db::runners::Runner;
use slath_git::ObjectId;
use slath_git::browse::is_on_branch_or_tag;
use slath_runner_protocol::{FindActions, FoundAction, FoundActions, MAX_ACTIONS, WantedAction};

use crate::Services;
use crate::error::{Result, ServiceError};
use crate::repos::RepoAccess;

impl Services {
    /// Finds each action, or says why it isn't there.
    pub async fn find_actions(
        &self,
        runner: &Runner,
        task: &str,
        find: &FindActions,
    ) -> Result<FoundActions> {
        let job = self.job_of_task(runner, task).await?;
        if find.actions.len() > MAX_ACTIONS {
            let why = format!("There can be at most {MAX_ACTIONS}.");
            return Err(ServiceError::invalid("actions", "too_many", why));
        }
        let mut actions = Vec::with_capacity(find.actions.len());
        for wanted in &find.actions {
            actions.push(self.find_action(&job, wanted).await?);
        }
        Ok(FoundActions { actions })
    }

    async fn find_action(&self, job: &Subject, wanted: &WantedAction) -> Result<FoundAction> {
        let asked = &wanted.repository;
        let problem = |why: String| Ok(FoundAction::Problem(why));
        let Some((owner, name)) = asked.split_once('/') else {
            return problem("An action needs `owner/name`.".to_owned());
        };
        let Ok(commit) = ObjectId::parse(&wanted.commit) else {
            return problem("An action needs the full hash of a commit.".to_owned());
        };
        let mut without = None;
        for (namespace, name) in self.config.ci.places_of(owner, name) {
            let Some(a) = self.readable(job, &namespace, &name).await? else {
                continue;
            };
            let place = format!("{}/{}", a.repo.namespace, a.repo.name);
            let git_dir = self.repo_path(a.repo.id);
            let is_there = is_on_branch_or_tag(&self.runner, &git_dir, &commit).await;
            if is_there.map_err(ServiceError::internal)? {
                return Ok(FoundAction::Repository(place));
            }
            without.get_or_insert(place);
        }
        let short = wanted.commit.get(..12).unwrap_or(&wanted.commit);
        problem(match without {
            Some(place) => format!("No branch or tag of `{place}` has the commit {short}."),
            None => format!(
                "This server has no repository for it that the job can read. If it's from \
                 GitHub, an administrator can add it with `slath admin actions-mirror sync \
                 https://github.com/{asked}`."
            ),
        })
    }

    /// A repository, also under an old name: the commit says what's in it.
    async fn readable(&self, job: &Subject, ns: &str, name: &str) -> Result<Option<RepoAccess>> {
        let mut found = self.repo_access(job, ns, name, Action::RepoRead).await;
        if let Err(ServiceError::Moved { namespace, name }) = &found {
            found = self
                .repo_access(job, namespace, name, Action::RepoRead)
                .await;
        }
        match found {
            Ok(access) => Ok(Some(access)),
            Err(ServiceError::NotFound | ServiceError::Forbidden | ServiceError::Blocked) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}
