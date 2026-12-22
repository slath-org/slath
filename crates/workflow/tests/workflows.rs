// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Reads whole workflow files.
#![allow(clippy::unwrap_used, clippy::panic)]

use slath_workflow::step::{Action, Shell};
use slath_workflow::{Setting, Workflow, parse};

fn problems(text: &str) -> Vec<String> {
    let parsed = parse(text);
    parsed.problems.iter().map(ToString::to_string).collect()
}

fn good(text: &str) -> Workflow {
    assert_eq!(problems(text), [""; 0], "{text}");
    parse(text).workflow.unwrap()
}

/// A workflow with these lines in its only job, from line 3.
fn with_job(lines: &str) -> String {
    let lines = lines.lines().map(|line| format!("    {line}\n"));
    format!(
        "on: push\njobs: {{a: {{\n{}  }}}}\n",
        lines.collect::<String>()
    )
}

/// A workflow with this step, whose keys start in line 5.
fn with_step(lines: &str) -> String {
    let lines = lines.lines().map(|line| format!("        {line}\n"));
    let head = "on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      -\n";
    format!("{head}{}", lines.collect::<String>())
}

#[test]
fn a_usual_workflow_is_read() {
    let workflow = good(
        "name: CI
on:
  push:
    branches: [main]
  pull_request:
env: {RUST_BACKTRACE: 1, EMPTY: }
jobs:
  test:
    runs-on: ubuntu-latest
    timeout-minutes: 30
    outputs:
      version: ${{ steps.version.outputs.value }}
    steps:
      - id: version
        run: |
          echo \"value=1.0\" >> \"$GITHUB_OUTPUT\"
        shell: sh
      - run: make scan
        if: always()
  release:
    needs: test
    if: github.ref == 'refs/heads/main'
    runs-on: [self-hosted, linux]
    continue-on-error: ${{ vars.LAX == 'yes' }}
    steps:
      - run: make release
        env:
          VERSION: ${{ needs.test.outputs.version }}
",
    );
    assert_eq!(workflow.env[0].1.fixed(), Some("1"));
    assert_eq!(workflow.env[1].1.fixed(), Some(""));
    let [test, release] = &workflow.jobs[..] else {
        panic!("not two jobs")
    };
    assert!(matches!(test.timeout_minutes, Some(Setting::Fixed(30))));
    let Action::Run { script, shell, .. } = &test.steps[0].action;
    assert_eq!(script, "echo \"value=1.0\" >> \"$GITHUB_OUTPUT\"\n");
    assert_eq!(*shell, Some(Shell::Sh));
    assert!(test.steps[1].condition.as_ref().unwrap().checks_status);
    assert_eq!(release.needs, ["test"]);
    assert_eq!(release.runs_on.len(), 2);
    assert!(matches!(
        release.continue_on_error,
        Some(Setting::Computed(_))
    ));
}

#[test]
fn conf_ci_07_scripts_cannot_contain_expressions() {
    let run = with_step("run: |\n  echo a\n  echo ${{ github.head_ref }} ${{ 1 }}");
    let found = problems(&run);
    assert_eq!(found.len(), 2);
    assert!(found[0].starts_with("9:1: error: `run` can't contain `${{ }}`"));
    assert!(found[0].contains("`env`"), "{found:?}");
}

#[test]
fn conf_ci_05_jobs_every_mistake_is_reported_where_it_is() {
    for (job, problem) in [
        ("steps: [{run: x}]", "2:8: error: a job needs `runs-on`"),
        ("runs-on: x", "2:8: error: a job needs `steps`"),
        ("runs-on: x, steps: []", "2:8: error: a job needs `steps`"),
        (
            "runs-on: {group: x},\nsteps: [{run: x}]",
            "3:14: error: runner groups",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nenvironment: prod",
            "4:5: error: `environment` isn't supported in `jobs.<job>`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nuses: ./x.yml",
            "4:5: error: `uses` isn't supported",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ntimeout: 3",
            "4:5: error: `jobs.<job>` doesn't know `timeout`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ntimeout-minutes: 0",
            "4:22: error: `timeout-minutes` must be a whole number",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ncontinue-on-error: 'yes'",
            "4:24: error: `continue-on-error` must be",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nif: secrets.X == ''",
            "4:9: error: Unrecognized named-value: 'secrets'",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nenv: {a=b: 1}",
            "4:11: error: `a=b` can't be a name in `env`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nneeds: b",
            "2:8: error: `a` needs `b`, which doesn't exist",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nneeds: a",
            "2:8: error: these jobs wait for each other: `a` needs `a`",
        ),
    ] {
        let found = problems(&with_job(job));
        assert!(found[0].starts_with(problem), "{job}: {found:?}");
    }
}

#[test]
fn conf_ci_05_steps_every_mistake_is_reported_where_it_is() {
    for (step, problem) in [
        ("name: x", "7:9: error: a step needs `run`"),
        (
            "run: x\nshell: python",
            "8:16: error: `python` isn't supported",
        ),
        ("run: x\nid: a b", "8:13: error: `a b` can't be an `id`"),
        (
            "run: x\nif: secrets.A",
            "8:13: error: Unrecognized named-value",
        ),
        (
            "run: x\nif: ${{ 1 }} == 1",
            "8:13: error: text around `${{ }}`",
        ),
        (
            "run: x\nworking_directory: x",
            "8:9: error: `jobs.<job>.steps[*]` doesn't know `working_directory`; did you mean `working-directory`?",
        ),
    ] {
        let found = problems(&with_step(step));
        assert!(found[0].starts_with(problem), "{step}: {found:?}");
    }
}

#[test]
fn a_circle_of_jobs_is_named_without_those_that_wait_for_it() {
    let job = |id: &str, needs: &str| {
        format!("  {id}: {{needs: [{needs}], runs-on: x, steps: [{{run: x}}]}}\n")
    };
    let jobs = [
        job("a", "b"),
        job("b", "c, e"),
        job("c", "d"),
        job("d", "b"),
        job("e", ""),
    ];
    let found = problems(&format!("on: push\njobs:\n{}", jobs.concat()));
    assert_eq!(
        found,
        ["4:3: error: these jobs wait for each other: `b` needs `c` needs `d` needs `b`"]
    );
}

#[test]
fn names_that_never_have_a_value_are_warnings() {
    let text = "on: {workflow_dispatch: {inputs: {x: }}}
jobs:
  a:
    runs-on: x
    env: {A: '${{ needs.b.outputs.x }}', B: '${{ inputs.X }}', C: '${{ inputs.y }}'}
    steps:
      - {id: one, run: x}
      - {if: steps.One.outcome && steps.two.outcome, run: x}
";
    let parsed = parse(text);
    assert!(parsed.workflow.is_some());
    let found = problems(text);
    let expected = [
        "5:15: warning: `needs.b` is always empty: this job's `needs`",
        "5:68: warning: `inputs.y` is always empty: `on.workflow_dispatch` has no",
        "8:14: warning: `steps.two` is always empty: no step",
    ];
    assert_eq!(found.len(), expected.len(), "{found:?}");
    for (found, expected) in found.iter().zip(expected) {
        assert!(found.starts_with(expected), "{found}");
    }
}
