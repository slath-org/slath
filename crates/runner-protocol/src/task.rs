// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! One job, with everything a runner needs to run it.
//!
//! The server has decided what runs and has computed all it can. What's
//! left are texts that may contain `${{ }}`, marked below: they name
//! secrets or the outcome of steps, which only the runner has.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use slath_workflow::expr::Value;

use crate::Secret;

/// Whose code a job runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// That of people who may write to the repository.
    Trusted,
    /// Anybody's.
    External,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub trust: Trust,
    pub job: Job,
    /// The contexts of expressions by name, except those that the runner
    /// makes itself: `env`, `job`, `runner`, `secrets`, and `steps`.
    pub contexts: BTreeMap<String, Value>,
    /// Empty for external jobs.
    #[serde(default)]
    pub secrets: BTreeMap<String, Secret>,
    /// For Git and the API, as far as the job's `permissions` go. It ends
    /// with the job.
    pub token: Secret,
    /// Only if the workflow asks for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
    pub limits: Limits,
    /// Inputs that an action runs as a script, as action and input. The
    /// runner reads the files of actions by the same rules as the server
    /// reads workflows.
    pub script_inputs: Vec<(String, String)>,
}

/// Whether the job can prove to other services what it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    /// A `GET` request of this URL with the token as its credential returns
    /// one. `&audience=` and a name can be added to the URL.
    Given { url: String, token: Secret },
    /// Why it can't, as a sentence for its log.
    Refused { why: String },
}

/// What a job may use; more ends it or is cut off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub seconds: u64,
    pub log_bytes: u64,
    /// Of all outputs together.
    pub output_bytes: u64,
    /// Of the rows in one report, as JSON.
    pub report_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// Its key in the workflow.
    pub id: String,
    pub name: String,
    /// What the steps run in; the runner's own choice if it's missing.
    pub container: Option<Container>,
    #[serde(default)]
    pub services: Vec<Service>,
    /// Those of the workflow first, then the job's.
    #[serde(default)]
    pub env: Vec<Variable>,
    /// Computed after the last step.
    #[serde(default)]
    pub outputs: Vec<Variable>,
    pub steps: Vec<Step>,
}

/// A name and its value, which may contain expressions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub image: String,
    #[serde(default)]
    pub env: Vec<Variable>,
}

/// A container beside the job, such as a database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    pub image: String,
    #[serde(default)]
    pub env: Vec<Variable>,
    #[serde(default)]
    pub ports: Vec<Port>,
    pub health: Option<Health>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    /// Where the job finds it; any free port if it's missing.
    pub published: Option<u16>,
    pub inside: u16,
    #[serde(default)]
    pub udp: bool,
}

/// How to tell that a service is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub command: String,
    pub interval_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub start_period_ms: Option<u64>,
    pub retries: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: Option<String>,
    /// It may contain expressions.
    pub name: Option<String>,
    /// Its `if`, with or without `${{ }}` around it.
    pub condition: Option<String>,
    #[serde(default)]
    pub env: Vec<Variable>,
    /// `true`, `false`, or an expression in `${{ }}`.
    pub continue_on_error: Option<String>,
    /// A number or an expression in `${{ }}`.
    pub timeout_minutes: Option<String>,
    pub action: Action,
}

impl Step {
    /// What the log and the page call it. The expressions in its name
    /// aren't computed yet.
    pub fn title(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.action {
            Action::Run { script, .. } => {
                let mut lines = script.lines().map(str::trim);
                let first = lines.find(|line| !line.is_empty());
                format!("Run {}", first.unwrap_or_default())
            }
            Action::Use { action, .. } => format!("Run {action}"),
        }
    }
}

/// What a step does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Run {
        /// Never contains expressions.
        script: String,
        shell: Option<Shell>,
        /// It may contain expressions.
        working_directory: Option<String>,
    },
    Use {
        action: Source,
        #[serde(default)]
        with: Vec<Variable>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shell {
    Bash,
    Sh,
}

/// Where an action comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Part of the runner, such as `actions/checkout`.
    BuiltIn(String),
    /// A directory of the workspace.
    Local(String),
    /// A repository of the instance at exactly this commit.
    Remote {
        /// As the workflow names it.
        repository: String,
        /// The directory in it; empty for the top.
        path: String,
        commit: String,
    },
}

/// As a workflow names it, without the commit.
impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuiltIn(name) => f.write_str(name),
            Self::Local(path) => write!(f, "./{path}"),
            Self::Remote {
                repository, path, ..
            } if path.is_empty() => f.write_str(repository),
            Self::Remote {
                repository, path, ..
            } => write!(f, "{repository}/{path}"),
        }
    }
}
