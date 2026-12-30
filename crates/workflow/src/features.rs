// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Writes the lists of `docs/ci/features.md` from what the parser reads,
//! and fails if the page is out of date.
#![allow(clippy::unwrap_used)]

use std::fmt::Write;

use crate::expr::{Function, Scope};
use crate::schema::{
    ACTION_RUNS, ACTIONS, CONCURRENCY, CONTAINER, DEFAULTS, DEFAULTS_RUN, DISPATCH, EVENTS, INPUT,
    JOB, MERGE_GROUP, MERGE_REQUEST, PERMISSIONS, PUSH, Place, SCHEDULE, SERVICE, STEP, STRATEGY,
    Support, WORKFLOW,
};
use crate::scopes;

const PLACES: [&Place; 17] = [
    &WORKFLOW,
    &EVENTS,
    &PUSH,
    &MERGE_REQUEST,
    &MERGE_GROUP,
    &DISPATCH,
    &INPUT,
    &SCHEDULE,
    &PERMISSIONS,
    &CONCURRENCY,
    &DEFAULTS,
    &DEFAULTS_RUN,
    &JOB,
    &STRATEGY,
    &CONTAINER,
    &SERVICE,
    &STEP,
];
const SCOPES: [(&str, Scope<'static>); 9] = [
    ("`run-name`, `concurrency`, `defaults`", scopes::RUN),
    ("`env` of the workflow", scopes::RUN_ENV),
    ("`if` of a job", scopes::JOB_IF),
    ("`strategy`", scopes::JOB_START),
    ("Other settings of a job", scopes::JOB),
    ("`env` of a job or container", scopes::JOB_ENV),
    ("Steps and the `outputs` of a job", scopes::STEP),
    (
        "Steps and `outputs` in an `action.yml`",
        scopes::ACTION_STEP,
    ),
    ("`default` of an input there", scopes::ACTION_INPUT),
];

fn place(out: &mut String, place: &Place) {
    writeln!(
        out,
        "### `{}`\n\n| Key | Meaning |\n| --- | --- |",
        place.name
    )
    .unwrap();
    let mut refused = String::new();
    for key in place.keys {
        match key.support {
            Support::Yes(does) => writeln!(out, "| `{}` | {does} |", key.name).unwrap(),
            Support::No(why) => writeln!(refused, "- `{}`: {why}", key.name).unwrap(),
        }
    }
    if !refused.is_empty() {
        write!(out, "\nNot supported:\n\n{refused}").unwrap();
    }
    out.push('\n');
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<_> = names.map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

fn generated() -> String {
    let mut out = String::new();
    for p in PLACES {
        place(&mut out, p);
    }
    out.push_str("## Built-in actions\n\n");
    for action in ACTIONS {
        place(&mut out, action);
    }
    out.push_str(
        "## Actions of repositories\n\nAn action is a directory with an `action.yml`, either in \
         the same repository or in another one. Its steps work like those of a job and follow the \
         same rules, but they can only use the secrets and variables that a workflow passes to \
         them as inputs. Slath only uses `inputs`, `outputs`, and `runs`. Everything else in the \
         file is there for people.\n\n",
    );
    place(&mut out, &ACTION_RUNS);
    out.push_str(
        "## Expressions\n\nWhat you can use in `${{ }}` depends on where it is. `slath` has the \
         same values as `github`, and three more:\n\n\
         - `slath.affected` tells you what a change touches. It contains the lists `projects` \
         and `classes`, the number `paths_count`, and `known`. If there's nothing to compare \
         with, `known` is `false`, and the lists contain all projects and path classes.\n\
         - `slath.changed_tests` lists the paths of the test files that a merge request adds or \
         changes. These are the files of the path class `tests`, or, if the repository doesn't \
         have this class, the files that look like tests.\n\
         - `slath.without_change` is `true` while a job runs without the change of its merge \
         request, and `false` otherwise.\n\n| Place | Contexts |\n| --- | --- |\n",
    );
    for (name, scope) in SCOPES {
        writeln!(out, "| {name} | {} |", list(scope.contexts.iter().copied())).unwrap();
    }
    let everywhere = Function::ALL.into_iter().filter(|f| f.works_everywhere());
    let status = scopes::JOB_IF.functions.iter();
    write!(
        out,
        "\nThe `if` of a step can use the same contexts as the step, except for `secrets`.\n\n\
         These functions work everywhere: {}. In the `if` of a job or step, you can also \
         use {}. `hashFiles` works everywhere in a step.\n",
        list(everywhere.map(Function::name)),
        list(status.map(|f| f.name())),
    )
    .unwrap();
    out
}

#[test]
fn conf_ci_05_features_the_page_lists_what_the_parser_reads() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/ci/features.md");
    let page = std::fs::read_to_string(path).unwrap();
    let marker = "SLATH_UPDATE_SNAPSHOTS=1 cargo test -p slath-workflow -->\n";
    let (written, _) = page.split_once(marker).unwrap();
    let expected = format!("{written}{marker}\n{}", generated());
    if std::env::var_os("SLATH_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(path, &expected).unwrap();
        return;
    }
    assert!(
        page == expected,
        "docs/ci/features.md is out of date; run \
         `SLATH_UPDATE_SNAPSHOTS=1 cargo test -p slath-workflow`"
    );
}

/// The examples in the guide are workflows that Slath accepts, except those
/// that show what GitHub does.
#[test]
fn conf_ci_05_the_guides_examples_are_good_workflows() {
    let guide = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/ci");
    let (mut good, mut of_github) = (0, 0);
    for page in std::fs::read_dir(guide).unwrap() {
        let page = page.unwrap().path();
        if page.extension().is_none_or(|kind| kind != "md") {
            continue;
        }
        let text = std::fs::read_to_string(&page).unwrap();
        for block in text.split("```yaml\n").skip(1) {
            let (example, _) = block.split_once("```").unwrap();
            // Examples in a list are indented.
            let indent = example.len() - example.trim_start_matches(' ').len();
            let lines = example.lines().map(|l| l.get(indent..).unwrap_or(""));
            let example = &lines.collect::<Vec<_>>().join("\n");
            if !example.lines().any(|line| line == "jobs:") {
                continue;
            }
            let problems = crate::parse(example, &crate::Options::default()).problems;
            if example.starts_with("# On GitHub") {
                assert_ne!(problems, [], "{}: {example}", page.display());
                of_github += 1;
            } else {
                assert_eq!(problems, [], "{}: {example}", page.display());
                good += 1;
            }
        }
    }
    assert!(good >= 2 && of_github >= 1);
}
