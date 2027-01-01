// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting a workflow by hand. Whatever is wrong with the request is said
//! before there is a run.

use std::collections::BTreeMap;

use slath_ci::github::{Dispatch, Place};
use slath_ci::own::Affected;
use slath_ci::start::{File, Start, starts};
use slath_core::authz::{Action, Subject, UserKind};
use slath_db::repos::Repo;
use slath_git::args::RefName;
use slath_git::{ObjectId, browse};
use slath_workflow::dispatch::fill_in;
use slath_workflow::event::Event;
use slath_workflow::trigger::Input;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Services;
use crate::ci_run_access::RunDetails;
use crate::ci_runs::{Trigger, starts_workflows};
use crate::error::{FieldError, Result, ServiceError};
use crate::repos::RepoAccess;

/// What to start.
#[derive(Debug, Clone, Default)]
pub struct DispatchRequest {
    /// The workflow's file, with or without its directory.
    pub workflow: String,
    /// A branch, or the full name of a branch or tag; the default branch if
    /// missing.
    pub ref_name: Option<String>,
    /// As text; the workflow says what they have to be.
    pub inputs: BTreeMap<String, String>,
}

/// What can be started by hand at a branch or tag.
#[derive(Debug, Clone, Default)]
pub struct Startable {
    pub workflows: Vec<StartableWorkflow>,
    /// Files with errors and what's wrong with them: nobody can tell
    /// whether they could be started.
    pub broken: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct StartableWorkflow {
    pub path: String,
    pub name: String,
    pub inputs: Vec<Input>,
}

/// A branch or tag that a request names, and where it is now.
struct Named {
    full: String,
    name: RefName,
    head: ObjectId,
    commit: ObjectId,
}

impl Services {
    /// Whether someone may start workflows by hand. Bots can't.
    pub fn may_dispatch(&self, a: &RepoAccess, subject: &Subject) -> bool {
        let is_person = matches!(
            subject,
            Subject::User {
                kind: UserKind::Human,
                ..
            }
        );
        self.config.ci.enabled && is_person && a.can(subject, Action::CiDispatch)
    }

    /// The workflows that can be started by hand at a branch or tag, for
    /// someone who may do that.
    pub async fn startable_workflows(
        &self,
        subject: &Subject,
        (ns, name): (&str, &str),
        ref_name: Option<&str>,
    ) -> Result<Startable> {
        let a = self
            .repo_access(subject, ns, name, Action::CiDispatch)
            .await?;
        if !self.may_dispatch(&a, subject) {
            return Err(ServiceError::Forbidden);
        }
        let named = self.named_ref(&a.repo, ref_name).await?;
        let mut found = Startable::default();
        let files = self.workflow_files(&a.repo, &named.commit).await?;
        for start in self.starts_by_hand(files).await? {
            match start.workflow {
                Ok(workflow) => found.workflows.push(StartableWorkflow {
                    path: start.path,
                    name: start.name,
                    inputs: workflow.on.dispatch.unwrap_or_default(),
                }),
                Err(why) => found.broken.push((start.path, why)),
            }
        }
        Ok(found)
    }

    /// Finds a branch or tag that may start workflows.
    async fn named_ref(&self, repo: &Repo, given: Option<&str>) -> Result<Named> {
        let full = full_name(given, &repo.default_branch);
        let no_ref = || ServiceError::invalid("ref", "not_found", "No such branch or tag.");
        let name = RefName::parse(full.clone()).map_err(|_| no_ref())?;
        if !starts_workflows(name.as_bytes()) {
            return Err(no_ref());
        }
        let head = self.branch_head(repo.id, &name).await?;
        let head = head.ok_or_else(no_ref)?;
        // A tag may point to something else than a commit.
        let dir = self.repo_path(repo.id);
        let commit = browse::resolve_commit(&self.runner, &dir, head.as_str().as_bytes()).await;
        let commit = commit.map_err(ServiceError::internal)?.ok_or_else(no_ref)?;
        Ok(Named {
            full,
            name,
            head,
            commit,
        })
    }

    /// The workflows of a commit that have `workflow_dispatch`, and files
    /// with errors. It needs all files, since they decide each other's
    /// names.
    async fn starts_by_hand(&self, files: Vec<File>) -> Result<Vec<Start>> {
        let options = self.workflow_options();
        let find = move || starts(files, &options, &Event::Dispatch);
        self.render_document(find).await
    }

    /// Starts a workflow at the commit that a branch or tag has now.
    pub async fn dispatch_workflow(
        &self,
        subject: &Subject,
        (ns, name): (&str, &str),
        request: &DispatchRequest,
    ) -> Result<RunDetails> {
        let a = self
            .repo_access(subject, ns, name, Action::CiDispatch)
            .await?;
        let Subject::User { id: by, kind, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        if *kind != UserKind::Human {
            return Err(ServiceError::Forbidden);
        }
        if !self.config.ci.enabled {
            let message = "CI is turned off on this instance.";
            return Err(ServiceError::invalid("workflow", "disabled", message));
        }
        let chars = |text: &String| text.chars().count();
        let size: usize = request
            .inputs
            .iter()
            .map(|(name, value)| chars(name) + chars(value))
            .sum();
        let most = self.config.limits.ci_input_chars;
        if size > most {
            let message = format!("The inputs have more than {most} characters.");
            return Err(ServiceError::invalid("inputs", "too_long", message));
        }

        let repo = &a.repo;
        let named = self.named_ref(repo, request.ref_name.as_deref()).await?;
        let (ref_name, commit) = (&named.name, &named.commit);
        let (start, affected) = self
            .workflow_to_start(repo, commit, &request.workflow)
            .await?;
        let inputs = match &start.workflow {
            Ok(workflow) => {
                let declared = workflow.on.dispatch.as_deref().unwrap_or_default();
                fill_in(declared, &request.inputs).map_err(|problems| {
                    let field = |p: slath_workflow::dispatch::InputProblem| {
                        let message = format!("{} {}.", p.name, p.message);
                        FieldError::new(&format!("inputs.{}", p.name), "invalid", message)
                    };
                    ServiceError::Invalid(problems.into_iter().map(field).collect())
                })?
            }
            Err(why) => {
                let why = why.clone();
                return Err(ServiceError::invalid("workflow", "invalid", why));
            }
        };

        // Who starts it answers for that, not for what others pushed there.
        let source = (repo.id, ref_name.as_bytes());
        let standing = self.standing_of_head(repo, source, named.head.as_str());
        let standing = standing.await?;
        let actor = self.ci_actor(Some(*by)).await?;
        let server = self.web_base();
        let id = repo.id.to_string();
        let github = Dispatch {
            place: Place {
                server: &server,
                owner: &repo.namespace,
                repository: &repo.name,
                id: &id,
                default_branch: &repo.default_branch,
                actor: &actor,
            },
            full_ref: &named.full,
            commit: commit.as_str(),
            workflow: &start.path,
            inputs: &inputs,
        }
        .context();
        let trigger = Trigger {
            repo,
            key: format!("dispatch:{}", Uuid::now_v7()),
            event: "workflow_dispatch",
            commit,
            ref_name: ref_name.as_bytes(),
            at: OffsetDateTime::now_utc(),
            actor: Some(*by),
            mr: None,
            standing,
            is_by_known_author: false,
            github,
            inputs,
            changed_tests: None,
            affected,
        };
        let number = self.start_run(&trigger, start).await?;
        let number = number.ok_or_else(|| ServiceError::internal("the run exists already"))?;
        self.ci_run(subject, (ns, name), number.into()).await
    }

    /// The workflow of a commit that a request names, if it can be started
    /// by hand there.
    async fn workflow_to_start(
        &self,
        repo: &Repo,
        commit: &ObjectId,
        workflow: &str,
    ) -> Result<(Start, Option<Affected>)> {
        let refuse = |code, message| ServiceError::invalid("workflow", code, message);
        let files = self.workflow_files(repo, commit).await?;
        let is_named = |path: &str| {
            path == workflow
                || path
                    .rsplit_once('/')
                    .is_some_and(|(_, name)| name == workflow)
        };
        let path = files.iter().map(|file| &file.path).find(|p| is_named(p));
        let Some(path) = path.cloned() else {
            return Err(refuse("not_found", "This commit has no such workflow."));
        };
        let affected = self.affected(repo, &files, None).await?;
        let mut started = self.starts_by_hand(files).await?.into_iter();
        let start = started.find(|start| start.path == path);
        let start = start.ok_or_else(|| {
            let message = "This workflow can’t be started by hand: \
                           its `on` has no `workflow_dispatch`.";
            refuse("not_startable", message)
        })?;
        Ok((start, affected))
    }
}

/// The full name of a branch or tag as given.
pub(crate) fn full_name(given: Option<&str>, default_branch: &str) -> String {
    match given {
        Some(name) if name.starts_with("refs/") => name.to_owned(),
        name => format!("refs/heads/{}", name.unwrap_or(default_branch)),
    }
}
