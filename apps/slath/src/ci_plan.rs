// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci plan`: which jobs an event would run, before it happens
//! (schema: `docs/cli/ci-plan.schema.json`).

mod changes;
mod files;
mod json;
mod report;

use std::process::ExitCode;

use slath_ci::difference::{WorkflowDifference, difference};
use slath_ci::foreseen::contexts;
use slath_ci::preview::{Fate, JobPreview, Preview, preview};
use slath_ci::start::File;
use slath_git::GitError;
use slath_git::checkout::{Checkout, Known};
use slath_workflow::event::{Event, Files};
use slath_workflow::expr::{Object, Value};
use slath_workflow::settings::{Access, Permissions};
use slath_workflow::trigger::Activity;
use slath_workflow::yaml::MAX_BYTES;
use slath_workflow::{DIRECTORY, GITHUB_DIRECTORY, Options};

use crate::ci_pin::{git, reason};
use crate::output::{OutputFormat, fail, print_json, runtime};

#[derive(Debug, clap::Args)]
pub struct Asked {
    /// What would happen. For a merge request, new commits in an open one.
    #[arg(long, value_enum, default_value_t)]
    event: Kind,
    /// The branch it happens on, or that a merge request comes from
    /// (default: the current one).
    #[arg(long)]
    branch: Option<String>,
    /// The branch a merge request goes into (default: the server's
    /// default branch).
    #[arg(long)]
    target: Option<String>,
    /// A push of this tag instead.
    #[arg(long, conflicts_with_all = ["event", "branch", "target", "changed"])]
    tag: Option<String>,
    /// A file that would change; may be repeated (default: what differs
    /// from the server's branch, with what isn't committed).
    #[arg(long, value_name = "PATH")]
    changed: Vec<String>,
    /// A variable of the repository; may be repeated.
    #[arg(long = "var", value_name = "NAME=VALUE")]
    variables: Vec<String>,
    /// Show what changes in the workflows since the checkout left this
    /// branch or commit (default: what the changed files count from).
    #[arg(long, value_name = "REVISION")]
    base: Option<String>,
    /// Read .github/workflows, too, for a repository that's set to do so.
    #[arg(long)]
    with_github: bool,
    #[arg(long, value_enum, default_value_t)]
    output: OutputFormat,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
enum Kind {
    #[default]
    Push,
    MergeRequest,
    /// Somebody starts the workflows by hand.
    Manual,
}

/// What would happen, as far as the options and the checkout say it.
#[derive(Debug, Default)]
struct Situation {
    kind: Kind,
    branch: Option<String>,
    target: Option<String>,
    tag: Option<String>,
    /// None if there's nothing to compare with.
    changed: Option<Vec<String>>,
    /// What the changes count from.
    since: Option<Known>,
}

/// What the answer is made of.
struct Plan {
    situation: Situation,
    workflows: Vec<Preview>,
    changes: Option<Changes>,
}

/// What changes in the workflows themselves.
struct Changes {
    /// Since when, in words of the person or the checkout.
    since: String,
    workflows: Vec<WorkflowDifference>,
}

/// Prints what would run; fails if something can't.
pub fn run(asked: &Asked) -> ExitCode {
    let plan = match plan(asked) {
        Ok(plan) => plan,
        Err(message) => return fail(asked.output, &message),
    };
    let ok = plan.workflows.iter().all(is_fine);
    match asked.output {
        OutputFormat::Text => {
            print!("{}", report::report(&plan.situation, &plan.workflows));
            print!(
                "{}",
                plan.changes
                    .as_ref()
                    .map(changes::report)
                    .unwrap_or_default()
            );
        }
        OutputFormat::Json => print_json(&json::as_json(ok, &plan)),
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn plan(asked: &Asked) -> Result<Plan, String> {
    let variable = |given: &String| match given.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), Value::from(value))),
        _ => Err(format!("--var {given}: write it as NAME=VALUE")),
    };
    let variables = asked.variables.iter().map(variable);
    let variables: Object = variables.collect::<Result<_, _>>()?;
    let here = std::env::current_dir().map_err(|e| format!("can't read this directory: {e}"))?;
    let git = git()?;
    let ask = async {
        let checkout = match &git {
            Some(git) => Checkout::find(git, &here).await.map_err(|e| failed(&e))?,
            None => None,
        };
        let root = checkout.as_ref().map_or(&here, |checkout| &checkout.root);
        let files = files::read(root, asked.with_github)?;
        let situation = look(asked, checkout.as_ref()).await?;
        let changes = match &checkout {
            Some(checkout) => changes_since(asked, checkout, &situation, &files).await?,
            None if asked.base.is_some() => return Err("--base needs a checkout".into()),
            None => None,
        };
        Ok::<_, String>((files, situation, changes))
    };
    let (files, situation, changes) = runtime()?.block_on(ask)?;
    Ok(Plan {
        workflows: situation.preview(files, variables),
        situation,
        changes,
    })
}

fn failed(error: &GitError) -> String {
    format!("can't read the checkout: {}", reason(error))
}

/// Compares the workflows with those of the revision that was asked for,
/// or else of the one that the changed files count from.
async fn changes_since(
    asked: &Asked,
    checkout: &Checkout<'_>,
    situation: &Situation,
    files: &[File],
) -> Result<Option<Changes>, String> {
    let (since, commit) = match (&asked.base, &situation.since) {
        (Some(base), _) => {
            let commit = checkout.commit(base).await.map_err(|e| failed(&e))?;
            let commit = commit.ok_or_else(|| format!("--base {base}: there's no such commit"))?;
            let left = checkout.left(&commit).await.map_err(|e| failed(&e))?;
            (base.clone(), left.unwrap_or(commit))
        }
        (None, Some(since)) => (since.name.clone(), since.commit.clone()),
        (None, None) => return Ok(None),
    };
    let directories = [DIRECTORY, GITHUB_DIRECTORY];
    let before = checkout.files_at(&commit, &directories, MAX_BYTES).await;
    let before = files::choose(&before.map_err(|e| failed(&e))?, asked.with_github);
    Ok(Some(Changes {
        since,
        workflows: difference(&before, files, &Options::default()),
    }))
}

/// Completes what the options say with what the checkout knows.
async fn look(asked: &Asked, checkout: Option<&Checkout<'_>>) -> Result<Situation, String> {
    if asked.tag.is_some() {
        return Ok(Situation {
            tag: asked.tag.clone(),
            ..Situation::default()
        });
    }
    let failed = |e: GitError| failed(&e);
    let mut found = Situation {
        kind: asked.event,
        branch: asked.branch.clone(),
        target: asked.target.clone(),
        ..Situation::default()
    };
    if let (None, Some(checkout)) = (&found.branch, checkout) {
        found.branch = checkout.branch().await.map_err(failed)?;
    }
    let branch = found.branch.clone().unwrap_or_default();
    let mut since = None;
    match asked.event {
        Kind::Manual => return Ok(found),
        Kind::Push if branch.is_empty() => {
            return Err("which branch would you push? Name it with --branch".into());
        }
        Kind::Push => {
            if let Some(checkout) = checkout {
                since = compared(checkout, &branch).await.map_err(failed)?;
            }
        }
        Kind::MergeRequest => {
            if let Some(checkout) = checkout {
                let target = match &found.target {
                    Some(target) => checkout.on_server(target).await,
                    None => checkout.default_branch(&branch).await,
                };
                let target = target.map_err(failed)?;
                found.target = found.target.or(target.as_ref().map(|t| t.branch.clone()));
                since = left(checkout, target).await.map_err(failed)?;
            }
            if found.target.is_none() {
                return Err("which branch does it go into? Name it with --target".into());
            }
        }
    }
    if !asked.changed.is_empty() {
        found.changed = Some(asked.changed.clone());
    } else if let (Some(checkout), Some(since)) = (checkout, since) {
        let changed = checkout
            .changed_since(&since.commit)
            .await
            .map_err(failed)?;
        (found.changed, found.since) = (Some(changed), Some(since));
    }
    Ok(found)
}

/// What a push is compared with. A new branch counts from where it left
/// the default branch, like on the server.
async fn compared(checkout: &Checkout<'_>, branch: &str) -> Result<Option<Known>, GitError> {
    if let Some(before) = checkout.on_server(branch).await? {
        return Ok(Some(before));
    }
    let default = checkout.default_branch(branch).await?;
    left(checkout, default.filter(|default| default.branch != branch)).await
}

async fn left(checkout: &Checkout<'_>, from: Option<Known>) -> Result<Option<Known>, GitError> {
    let Some(from) = from else {
        return Ok(None);
    };
    let commit = checkout.left(&from.commit).await?;
    Ok(commit.map(|commit| Known { commit, ..from }))
}

impl Situation {
    fn preview(&self, files: Vec<File>, variables: Object) -> Vec<Preview> {
        let changed: Option<Vec<&str>> = self
            .changed
            .as_ref()
            .map(|files| files.iter().map(String::as_str).collect());
        let changed = changed.as_deref().map_or(Files::Unknown, Files::Known);
        let branch = self.branch.as_deref();
        let event = match (&self.tag, self.kind) {
            (Some(name), _) => Event::PushedTag { name },
            (None, Kind::Push) => Event::PushedBranch {
                name: branch.unwrap_or_default(),
                files: changed,
            },
            (None, Kind::MergeRequest) => Event::MergeRequest {
                activity: Activity::Synchronize,
                target: self.target.as_deref().unwrap_or_default(),
                files: changed,
            },
            (None, Kind::Manual) => Event::Dispatch,
        };
        let contexts = contexts(&event, branch, variables);
        preview(files, &Options::default(), &event, &contexts)
    }
}

fn is_fine(workflow: &Preview) -> bool {
    let fails = |job: &JobPreview| matches!(job.fate, Fate::Fails(_));
    let jobs = workflow.result.as_ref();
    jobs.is_ok_and(|jobs| !jobs.iter().any(fails))
}

fn permissions(of: Permissions) -> [(&'static str, &'static str); 4] {
    let name = |access| match access {
        Access::None => "none",
        Access::Read => "read",
        Access::Write => "write",
    };
    [
        ("contents", name(of.contents)),
        ("statuses", name(of.statuses)),
        ("issues", name(of.issues)),
        ("merge_requests", name(of.merge_requests)),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_a_name_and_a_value() {
        let asked = |variable: &str| Asked {
            event: Kind::Push,
            branch: None,
            target: None,
            tag: None,
            changed: Vec::new(),
            variables: vec![variable.to_owned()],
            base: None,
            with_github: false,
            output: OutputFormat::Text,
        };
        for wrong in ["NAME", "=value"] {
            let problem = plan(&asked(wrong)).err().unwrap();
            assert_eq!(problem, format!("--var {wrong}: write it as NAME=VALUE"));
        }
    }
}
