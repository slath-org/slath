// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! A workflow file as a whole.

use crate::job::Job;
use crate::reader::{Options, Reader, Values};
use crate::schema::WORKFLOW;
use crate::settings::{Concurrency, Defaults, Permissions};
use crate::trigger::Triggers;
use crate::{Problem, Template, scopes, yaml};

/// Where a repository has its workflows.
pub const DIRECTORY: &str = ".slath/workflows";
/// The most workflow files a repository may have.
pub const MAX_FILES: usize = 50;

/// Whether a file in [`DIRECTORY`] with this name is a workflow.
pub fn is_workflow_file(name: &str) -> bool {
    name.strip_suffix(".yml")
        .or_else(|| name.strip_suffix(".yaml"))
        .is_some_and(|stem| !stem.is_empty())
}

#[derive(Debug, Clone)]
pub struct Workflow {
    pub name: Option<String>,
    pub run_name: Option<Template>,
    pub on: Triggers,
    pub env: Values,
    pub defaults: Defaults,
    pub permissions: Option<Permissions>,
    pub concurrency: Option<Concurrency>,
    pub jobs: Vec<Job>,
}

/// What reading a file gave.
#[derive(Debug)]
pub struct Parsed {
    /// Missing if there's an error.
    pub workflow: Option<Workflow>,
    /// In the order of the file.
    pub problems: Vec<Problem>,
}

/// Reads a workflow file. Whatever Slath doesn't support is an error with
/// its place, so a workflow never runs differently from what it says.
pub fn parse(text: &str, options: &Options) -> Parsed {
    let root = match yaml::read(text) {
        Ok(root) => root,
        Err(problems) => {
            return Parsed {
                workflow: None,
                problems,
            };
        }
    };
    let mut reader = Reader {
        options: options.clone(),
        ..Reader::default()
    };
    let workflow = Workflow::read(&root, &mut reader);
    Parsed {
        workflow: (!reader.problems.failed()).then_some(workflow),
        problems: reader.problems.into_list(),
    }
}

impl Workflow {
    fn read(root: &yaml::Node, reader: &mut Reader) -> Self {
        let fields = reader.fields(root, &WORKFLOW);
        let name = fields.get("name").and_then(|n| reader.text(n, "`name`"));
        let run_name = fields.get("run-name");
        let on = fields.get("on");
        if on.is_none() {
            reader.error(root.at, "a workflow needs `on`, which says what starts it");
        }
        let workflow = Self {
            name: name.map(str::to_owned),
            run_name: run_name.and_then(|n| reader.template(n, "`run-name`", scopes::RUN)),
            on: on.map_or_else(Triggers::default, |on| Triggers::read(on, reader)),
            env: fields.get("env").map_or_else(Vec::new, |node| {
                reader.values(node, "`env`", scopes::RUN_ENV)
            }),
            defaults: Defaults::read(fields, scopes::RUN, reader),
            permissions: Permissions::read(fields, reader),
            concurrency: Concurrency::read(fields, scopes::RUN, reader),
            jobs: match fields.get("jobs") {
                Some(node) => Job::read_all(node, reader),
                None => {
                    reader.error(root.at, "a workflow needs `jobs`");
                    Vec::new()
                }
            },
        };
        let inputs = workflow.on.dispatch.as_deref().unwrap_or_default();
        reader.check_references(
            0,
            "inputs",
            inputs.iter().map(|input| input.name.as_str()),
            "`on.workflow_dispatch` has no such input",
        );
        workflow
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::MAX_PROBLEMS;

    fn parsed(text: &str) -> Parsed {
        parse(text, &Options::default())
    }

    #[test]
    fn problems_come_in_the_order_of_the_file() {
        let parsed = parsed("on: release\nrun-name: a ${{ secrets.X }}\nnme: x\njobs: {}\n");
        assert!(parsed.workflow.is_none());
        let places: Vec<_> = parsed.problems.iter().map(|p| p.at.line).collect();
        assert_eq!(places, [1, 2, 3, 4]);
        let problem = &parsed.problems[1];
        assert_eq!(problem.at.column, 17);
        assert_eq!(problem.message, "Unrecognized named-value: 'secrets'");
    }

    #[test]
    fn conf_ci_05_a_file_full_of_mistakes_is_refused_quickly() {
        let start = "on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - run: |\n";
        let text = format!("{start}          {}\n", "${{ x }}".repeat(60_000));
        let parsed = parsed(&text);
        assert!(parsed.workflow.is_none());
        assert_eq!(parsed.problems.len(), MAX_PROBLEMS + 1);
        let last = &parsed.problems[MAX_PROBLEMS].message;
        assert_eq!(last, "only 200 problems are listed; there are more");
    }

    #[test]
    fn workflows_are_yaml_files() {
        assert!(is_workflow_file("ci.yml") && is_workflow_file("a.b.yaml"));
        assert!(!is_workflow_file(".yml") && !is_workflow_file("README.md"));
    }

    #[test]
    fn a_workflow_needs_a_trigger_and_jobs() {
        let problems = parsed("name: x").problems;
        assert!(problems[0].message.contains("needs `on`"));
        assert!(problems[1].message.contains("needs `jobs`"));
    }
}
