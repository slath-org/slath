// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci plan`: which jobs an event would run, before it happens
//! (schema: `docs/cli/ci-plan.schema.json`).

mod changes;
mod json;
pub mod report;

use std::process::ExitCode;

use slath_ci::difference::{WorkflowDifference, difference};
use slath_ci::foreseen::contexts;
use slath_ci::preview::{Fate, JobPreview, Preview, preview};
use slath_ci::start::File;
use slath_git::checkout::Checkout;
use slath_workflow::expr::Object;
use slath_workflow::settings::{Access, Permissions};
use slath_workflow::yaml::MAX_BYTES;
use slath_workflow::{DIRECTORY, GITHUB_DIRECTORY, Options};

use crate::ci_event::{Happens, Kind, Situation, failed, files, look};
use crate::ci_pin::git;
use crate::output::{OutputFormat, fail, print_json, runtime};

#[derive(Debug, clap::Args)]
pub struct Asked {
    #[command(flatten)]
    happens: Happens,
    /// Show what changes in the workflows since the checkout left this
    /// branch or commit (default: what the changed files count from).
    #[arg(long, value_name = "REVISION")]
    base: Option<String>,
    #[arg(long, value_enum, default_value_t)]
    output: OutputFormat,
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
    let variables = asked.happens.variables()?;
    let here = std::env::current_dir().map_err(|e| format!("can't read this directory: {e}"))?;
    let git = git()?;
    let ask = async {
        let checkout = match &git {
            Some(git) => Checkout::find(git, &here).await.map_err(|e| failed(&e))?,
            None => None,
        };
        let root = checkout.as_ref().map_or(&here, |checkout| &checkout.root);
        let files = files::read(root, asked.happens.with_github)?;
        let situation = look(&asked.happens, checkout.as_ref()).await?;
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
    let before = files::choose(&before.map_err(|e| failed(&e))?, asked.happens.with_github);
    Ok(Some(Changes {
        since,
        workflows: difference(&before, files, &Options::default()),
    }))
}

impl Situation {
    fn preview(&self, files: Vec<File>, variables: Object) -> Vec<Preview> {
        self.happens(|event, branch| {
            let contexts = contexts(event, branch, variables);
            preview(files, &Options::default(), event, &contexts)
        })
    }
}

fn is_fine(workflow: &Preview) -> bool {
    let fails = |job: &JobPreview| matches!(job.fate, Fate::Fails(_));
    let jobs = workflow.result.as_ref();
    jobs.is_ok_and(|jobs| !jobs.iter().any(fails))
}

fn permissions(of: Permissions) -> [(&'static str, &'static str); 5] {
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
        ("id_token", if of.id_token { "write" } else { "none" }),
    ]
}
