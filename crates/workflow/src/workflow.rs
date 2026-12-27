// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! A workflow file as a whole.

use crate::job::Job;
use crate::reader::{Options, Reader, Values};
use crate::schema::WORKFLOW;
use crate::settings::{Concurrency, Defaults, Permissions};
use crate::trigger::Triggers;
use crate::{Position, Problem, Template, scopes, yaml};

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
        if workflow.on.merge_request.is_none() {
            for at in workflow.need_a_change() {
                let message = "this has no effect: only a merge request has a change to \
                               leave out, so `on` needs `pull_request`";
                reader.problems.push(Problem::warning(at, message));
            }
        }
        workflow
    }

    /// Where jobs have to fail without the change.
    fn need_a_change(&self) -> impl Iterator<Item = Position> {
        self.jobs.iter().filter_map(|job| job.fails_without_change)
    }

    /// What GitHub refuses in a file that Slath accepts, for one that both
    /// read.
    #[must_use]
    pub fn unknown_to_github(&self) -> Vec<Problem> {
        let message = "GitHub refuses a file with `fails-without-change`; \
                       keep this workflow in `.slath/workflows`";
        let at = self.need_a_change();
        at.map(|at| Problem::warning(at, message)).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{MAX_PROBLEMS, Severity};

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
    fn conf_ci_14_only_a_merge_request_has_a_change_to_leave_out() {
        let job = "runs-on: x, steps: [{run: a}]";
        let text = |on: &str, value: &str| {
            format!(
                "on: {on}\njobs:\n  a: {{{job}, fails-without-change: {value}}}\n  b: {{{job}}}\n"
            )
        };
        let on = "[push, pull_request]";
        let good = parsed(&text(on, "true"));
        assert_eq!(good.problems, []);
        let workflow = good.workflow.unwrap();
        let has_to_fail: Vec<_> = workflow
            .jobs
            .iter()
            .map(|job| job.fails_without_change)
            .collect();
        assert!(has_to_fail[0].is_some() && has_to_fail[1].is_none());
        let [problem] = &workflow.unknown_to_github()[..] else {
            panic!()
        };
        assert_eq!((problem.at.line, problem.severity), (3, Severity::Warning));
        // It isn't set, so there's nothing to say.
        let off = parsed(&text("push", "false")).workflow.unwrap();
        assert_eq!(off.unknown_to_github(), []);

        let idle = parsed(&text("push", "true"));
        assert!(idle.workflow.is_some());
        assert!(idle.problems[0].message.starts_with("this has no effect"));
        // Known before anything runs, so not computed.
        for value in ["1", "'${{ github.actor }}'"] {
            let bad = parsed(&text(on, value));
            assert!(bad.workflow.is_none());
            assert!(
                bad.problems[0]
                    .message
                    .ends_with("must be `true` or `false`")
            );
        }
    }

    #[test]
    fn a_workflow_needs_a_trigger_and_jobs() {
        let problems = parsed("name: x").problems;
        assert!(problems[0].message.contains("needs `on`"));
        assert!(problems[1].message.contains("needs `jobs`"));
    }
}
