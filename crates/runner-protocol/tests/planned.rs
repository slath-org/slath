// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a runner gets of a job in a workflow file.
#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use serde_json::{Value, json};
use slath_runner_protocol::Job;
use slath_workflow::plan::{Plan, RunState};
use slath_workflow::{Options, parse};

/// The first of the jobs that the only job of a workflow becomes.
fn planned(text: &str) -> Value {
    let parsed = parse(text, &Options::default());
    let workflow = parsed.workflow.unwrap_or_else(|| {
        let problems = &parsed.problems;
        panic!("{problems:?}")
    });
    let job = &workflow.jobs[0];
    let plan = workflow.plan(job, &RunState::default(), &mut HashSet::new());
    let Plan::Run { jobs, .. } = plan.unwrap() else {
        panic!("the job is skipped");
    };
    let url = |repository: &str| format!("https://slath.example/{repository}.git");
    serde_json::to_value(Job::new(&workflow, job, &jobs[0], url)).unwrap()
}

#[test]
fn conf_ci_02_a_job_reaches_its_runner_as_the_file_has_it() {
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let job = planned(&format!(
        "on: push
env: {{A: 1.0, B: '${{{{ secrets.B }}}}'}}
defaults: {{run: {{shell: sh, working-directory: top}}}}
jobs:
  test:
    runs-on: x
    strategy: {{matrix: {{v: [13]}}}}
    container: {{image: 'debian:${{{{ matrix.v }}}}', env: {{C: c}}}}
    services:
      db:
        image: postgres:18
        ports: ['5432:5432', 53/udp]
        options: --health-cmd ready --health-interval 1m
      none: {{image: '${{{{ vars.NONE }}}}'}}
    env: {{A: '${{{{ matrix.v }}}}'}}
    defaults: {{run: {{working-directory: sub}}}}
    outputs: {{o: '${{{{ steps.s.outputs.o }}}}'}}
    steps:
      - id: s
        name: Say ${{{{ matrix.v }}}}
        if: ${{{{ always() }}}}
        run: echo
        timeout-minutes: 5
        continue-on-error: ${{{{ matrix.v == 13 }}}}
      - {{run: pwd, shell: bash, working-directory: own}}
      - {{uses: actions/checkout@v7, with: {{fetch-depth: 0}}}}
      - {{uses: ./tool/}}
      - {{uses: o/r/sub@{commit}, if: failure()}}
"
    ));
    let step = |step: Value| {
        let mut all = json!({
            "id": null, "name": null, "condition": null, "env": [],
            "continue_on_error": null, "timeout_minutes": null,
        });
        let all_fields = all.as_object_mut().unwrap();
        all_fields.extend(step.as_object().unwrap().clone());
        all
    };
    let expected = json!({
        "id": "test",
        "name": "test (13)",
        "container": {"image": "debian:13", "env": [{"name": "C", "value": "c"}]},
        "services": [{
            "name": "db",
            "image": "postgres:18",
            "env": [],
            "ports": [
                {"published": 5432, "inside": 5432, "udp": false},
                {"published": null, "inside": 53, "udp": true},
            ],
            "health": {
                "command": "ready", "interval_ms": 60_000, "timeout_ms": null,
                "start_period_ms": null, "retries": null,
            },
        }],
        // The runner takes the last of the same name.
        "env": [
            {"name": "A", "value": "1.0"},
            {"name": "B", "value": "${{ secrets.B }}"},
            {"name": "A", "value": "${{ matrix.v }}"},
        ],
        "outputs": [{"name": "o", "value": "${{ steps.s.outputs.o }}"}],
        "steps": [
            step(json!({
                "id": "s",
                "name": "Say ${{ matrix.v }}",
                "condition": "${{ always() }}",
                "timeout_minutes": "5",
                "continue_on_error": "${{ matrix.v == 13 }}",
                "action": {"run": {"script": "echo", "shell": "sh", "working_directory": "sub"}},
            })),
            step(json!({"action": {"run": {
                "script": "pwd", "shell": "bash", "working_directory": "own",
            }}})),
            step(json!({"action": {"use": {
                "action": {"built_in": "actions/checkout"},
                "with": [{"name": "fetch-depth", "value": "0"}],
            }}})),
            step(json!({"action": {"use": {"action": {"local": "tool"}, "with": []}}})),
            step(json!({"condition": "failure()", "action": {"use": {"action": {"remote": {
                "repository": "o/r", "path": "sub", "commit": commit,
                "url": "https://slath.example/o/r.git",
            }}, "with": []}}})),
        ],
    });
    assert_eq!(job, expected, "{job:#}");
}
