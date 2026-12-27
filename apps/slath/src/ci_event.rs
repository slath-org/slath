// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the workflows of a checkout are to react to, for the commands that
//! show or do what the server would: the options that say it, completed
//! with what the checkout knows.

pub mod files;

use slath_git::GitError;
use slath_git::checkout::{Checkout, Known};
use slath_workflow::event::{Event, Files};
use slath_workflow::expr::{Object, Value};
use slath_workflow::trigger::Activity;

use crate::ci_pin::reason;

#[derive(Debug, Default, clap::Args)]
pub struct Happens {
    /// What would happen. For a merge request, new commits in an open one.
    #[arg(long, value_enum, default_value_t)]
    pub event: Kind,
    /// The branch it happens on, or that a merge request comes from
    /// (default: the current one).
    #[arg(long)]
    pub branch: Option<String>,
    /// The branch a merge request goes into (default: the server's
    /// default branch).
    #[arg(long)]
    pub target: Option<String>,
    /// A push of this tag instead.
    #[arg(long, conflicts_with_all = ["event", "branch", "target", "changed"])]
    pub tag: Option<String>,
    /// A file that would change; may be repeated (default: what differs
    /// from the server's branch, with what isn't committed).
    #[arg(long, value_name = "PATH")]
    pub changed: Vec<String>,
    /// A variable of the repository; may be repeated.
    #[arg(long = "var", value_name = "NAME=VALUE")]
    pub variables: Vec<String>,
    /// Read .github/workflows, too, for a repository that's set to do so.
    #[arg(long)]
    pub with_github: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    #[default]
    Push,
    MergeRequest,
    /// Somebody starts the workflows by hand.
    Manual,
}

/// What would happen, as far as the options and the checkout say it.
#[derive(Debug, Default)]
pub struct Situation {
    pub kind: Kind,
    pub branch: Option<String>,
    pub target: Option<String>,
    pub tag: Option<String>,
    /// None if there's nothing to compare with.
    pub changed: Option<Vec<String>>,
    /// What the changes count from.
    pub since: Option<Known>,
}

impl Happens {
    pub fn variables(&self) -> Result<Object, String> {
        let given = self.variables.iter();
        let variable =
            |given| named("--var", given).map(|(name, value)| (name, Value::from(value)));
        given.map(|given: &String| variable(given)).collect()
    }
}

/// An option of the form `NAME=VALUE`.
pub fn named<'a>(option: &str, given: &'a str) -> Result<(String, &'a str), String> {
    match given.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), value)),
        _ => Err(format!("{option} {given}: write it as NAME=VALUE")),
    }
}

pub fn failed(error: &GitError) -> String {
    format!("can't read the checkout: {}", reason(error))
}

/// Completes what the options say with what the checkout knows.
pub async fn look(asked: &Happens, checkout: Option<&Checkout<'_>>) -> Result<Situation, String> {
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
    /// Calls this with the event, and the branch that it starts from.
    pub fn happens<T>(&self, then: impl FnOnce(&Event<'_>, Option<&str>) -> T) -> T {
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
        then(&event, branch)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_a_name_and_a_value() {
        let variables = |given: &str| {
            let happens = Happens {
                variables: vec![given.to_owned()],
                ..Happens::default()
            };
            happens.variables()
        };
        for wrong in ["NAME", "=value"] {
            let problem = variables(wrong).unwrap_err();
            assert_eq!(problem, format!("--var {wrong}: write it as NAME=VALUE"));
        }
        let all = variables("NAME=a=b").unwrap();
        assert_eq!(&*all.get("NAME").unwrap().to_text(), "a=b");
    }
}
