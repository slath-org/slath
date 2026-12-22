// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! A workflow file as a whole.

use crate::reader::Reader;
use crate::schema::WORKFLOW;
use crate::trigger::Triggers;
use crate::{Problem, Severity, Template, scopes, yaml};

#[derive(Debug, Clone)]
pub struct Workflow {
    pub name: Option<String>,
    pub run_name: Option<Template>,
    pub on: Triggers,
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
pub fn parse(text: &str) -> Parsed {
    let root = match yaml::read(text) {
        Ok(root) => root,
        Err(problems) => {
            return Parsed {
                workflow: None,
                problems,
            };
        }
    };
    let mut reader = Reader::default();
    let workflow = Workflow::read(&root, &mut reader);
    let mut problems = reader.problems;
    problems.sort_by_key(|problem| problem.at);
    let failed = problems.iter().any(|p| p.severity == Severity::Error);
    Parsed {
        workflow: (!failed).then_some(workflow),
        problems,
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
        Self {
            name: name.map(str::to_owned),
            run_name: run_name.and_then(|n| reader.template(n, "`run-name`", scopes::RUN)),
            on: on.map_or_else(Triggers::default, |on| Triggers::read(on, reader)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn problems_come_in_the_order_of_the_file() {
        let parsed = parse("on: release\nrun-name: a ${{ secrets.X }}\nnme: x\n");
        assert!(parsed.workflow.is_none());
        let places: Vec<_> = parsed.problems.iter().map(|p| p.at.line).collect();
        assert_eq!(places, [1, 2, 3]);
        let problem = &parsed.problems[1];
        assert_eq!(problem.at.column, 17);
        assert_eq!(problem.message, "Unrecognized named-value: 'secrets'");
    }

    #[test]
    fn a_workflow_needs_a_trigger() {
        let parsed = parse("name: x");
        assert!(parsed.problems[0].message.contains("needs `on`"));
        assert!(parse("on: push").workflow.unwrap().on.push.is_some());
    }
}
