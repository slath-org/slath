// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Whole jobs, with the helper on this machine.
#![allow(clippy::unwrap_used)]

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_runner_lib::git::Git;
use slath_runner_lib::log::Log;
use slath_runner_lib::place::Place;
use slath_runner_lib::steps::{Machine, Stop, Work, lock};
use slath_runner_protocol::Task;
use slath_runner_protocol::report::{End, JobResult, StepState};

/// How a job ended, its log, and the outcomes of its steps.
struct Done {
    end: End,
    log: Vec<String>,
    outcomes: Vec<String>,
    took: Duration,
}

struct Job {
    task: Value,
    limit: Duration,
    /// When it's cancelled.
    cancel_after: Option<Duration>,
}

impl Job {
    fn new(steps: &Value) -> Self {
        let github = json!({
            "sha": "abc", "ref_name": "main", "run_id": "7", "token": null,
            "event": {"n": 1}, "repositoryUrl": "x",
        });
        let task = json!({
            "id": "1", "trust": "trusted", "token": "the-token",
            "secrets": {"KEY": "it's secret"},
            "contexts": {"github": github, "matrix": {"os": "a"}},
            "job": {"id": "a", "name": "a", "steps": steps},
            "limits": {"seconds": 60, "log_bytes": 1_000_000, "output_bytes": 1000,
                "report_bytes": 10_000_000},
            "script_inputs": [],
        });
        Self {
            task,
            limit: Duration::from_secs(60),
            cancel_after: None,
        }
    }

    fn run(self) -> Done {
        let root = tempfile::tempdir().unwrap();
        for name in ["work", "temp", "home"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let mut helper = Command::new(env!("CARGO_BIN_EXE_slath-runner"))
            .arg("inside")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let task: Task = serde_json::from_value(self.task).unwrap();
        let log = Arc::new(Mutex::new(Log::new(&task)));
        let (orders, answers) = (helper.stdin.take().unwrap(), helper.stdout.take().unwrap());
        let print = {
            let log = log.clone();
            move |line: &str| lock(&log).printed(line)
        };
        let place = Place::new(orders, answers, print).unwrap();
        let machine = Machine {
            name: "m".to_owned(),
            os: "Linux",
            arch: "X64",
        };
        let git = Git {
            server: "http://localhost".to_owned(),
            directory: root.path().join("git"),
            ca_file: None,
            keeps_copies: false,
        };
        let stop = Stop::default();
        let start = Instant::now();
        let end = std::thread::scope(|scope| {
            if let Some(after) = self.cancel_after {
                let stop = &stop;
                scope.spawn(move || {
                    std::thread::sleep(after);
                    stop.cancel();
                });
            }
            let work = Work {
                task: &task,
                place: &place,
                log: &log,
                machine: &machine,
                git: &git,
                services: vec![("db".to_owned(), vec![(5432, 5433)])],
                root: root.path().to_str().unwrap().to_owned(),
                stop: &stop,
                deadline: start + self.limit,
            };
            work.run().unwrap()
        });
        drop(place);
        assert!(helper.wait().unwrap().success());
        let report = lock(&log).report();
        let outcome = |state| match state {
            StepState::Finished { outcome, .. } => format!("{outcome:?}"),
            other => format!("{other:?}"),
        };
        let root = root.path().to_str().unwrap();
        Done {
            end,
            log: report
                .rows
                .iter()
                .map(|row| row.text.replace(root, "ROOT"))
                .collect(),
            outcomes: report
                .steps
                .iter()
                .map(|step| outcome(step.state))
                .collect(),
            took: start.elapsed(),
        }
    }
}

fn run(script: &str) -> Value {
    json!({"action": {"run": {"script": script}}})
}

/// A step with more settings than its script.
fn with(script: &str, settings: Value) -> Value {
    let mut step = run(script);
    let Value::Object(settings) = settings else {
        panic!("not an object")
    };
    step.as_object_mut().unwrap().extend(settings);
    step
}

/// Only what the scripts print.
fn printed(done: &Done) -> Vec<&str> {
    let mut is_script = false;
    let mut lines = Vec::new();
    for line in &done.log {
        if line.starts_with("##[group]") {
            is_script = true;
        } else if line == "##[endgroup]" {
            is_script = false;
        } else if !is_script {
            lines.push(line.as_str());
        }
    }
    lines
}

#[test]
fn conf_ci_10_steps_pass_on_outputs_variables_and_paths() {
    let first = "echo \"a=1\" >> $GITHUB_OUTPUT\n\
        printf 'B<<E\\nx\\ny\\nE\\n' >> $GITHUB_ENV\n\
        mkdir bin; printf '#!/bin/sh\\necho tool' > bin/tool; chmod +x bin/tool\n\
        echo $PWD/bin >> $GITHUB_PATH";
    let env = json!([{"name": "OUT", "value": "${{ steps.one.outputs.a }}"}]);
    let second = "echo \"$OUT $B\" | tr '\\n' ' '; echo; tool; echo b=2 >> $GITHUB_OUTPUT";
    let mut job = Job::new(&json!([
        with(first, json!({"id": "one"})),
        with(second, json!({"id": "two", "env": env})),
    ]));
    job.task["job"]["outputs"] = json!([
        {"name": "sum", "value": "${{ steps.one.outputs.a }}${{ steps.two.outputs.b }}"},
        {"name": "key", "value": "${{ secrets.KEY }}"},
        {"name": "port", "value": "${{ job.services.db.ports['5432'] }}"},
    ]);
    let done = job.run();
    let left_out = "The output `key` is left out, since it has a secret in it.";
    assert_eq!(printed(&done), ["1 x y ", "tool", left_out]);
    let outputs = done
        .end
        .outputs
        .iter()
        .map(|(name, value)| format!("{name}={value}"));
    assert_eq!(outputs.collect::<Vec<_>>(), ["port=5433", "sum=12"]);
    assert_eq!(done.end.result, JobResult::Success);
    assert_eq!(done.outcomes, ["Success", "Success"]);
}

#[test]
fn conf_ci_10_a_step_knows_what_it_runs_for() {
    let secret = json!([
        {"name": "T", "value": "${{ github.token }}, ${{ secrets.KEY }}"},
        {"name": "GITHUB_SHA", "value": "other"},
        {"name": "WHERE", "value": "here"},
    ]);
    let place = |directory: &str| json!({"action": {"run": {"script": "pwd", "working_directory": directory}}});
    let mut job = Job::new(&json!([
        run("echo $CI $GITHUB_ACTIONS $GITHUB_SHA $GITHUB_RUN_ID $RUNNER_OS $RUNNER_ARCH $WHERE"),
        run(
            "pwd; echo $HOME; tr -d ' \\n' < $GITHUB_EVENT_PATH; echo; env | grep TOKEN || mkdir 'a b'"
        ),
        with("echo \"$T $GITHUB_SHA $WHERE\"", json!({"env": secret})),
        place("a b"),
        place("/"),
        place("none"),
    ]));
    job.task["job"]["container"] = json!({
        "image": "x", "env": [{"name": "WHERE", "value": "in ${{ matrix.os }}"}],
    });
    let done = job.run();
    let shown = printed(&done);
    let expected = [
        "true true abc 7 Linux X64 in a",
        "ROOT/work",
        "ROOT/home",
        "{\"n\":1}",
        // The token goes only to a step that names it, and never to the log.
        "***, *** abc here",
        "ROOT/work/a b",
        "/",
    ];
    assert_eq!(shown[..7], expected);
    let why = "##[error]The step can't be started in `ROOT/work/none`: ";
    assert!(shown[7].starts_with(why), "{}", shown[7]);
    assert_eq!(done.end.result, JobResult::Failure);
}

#[test]
fn conf_ci_10_a_failure_skips_what_does_not_ask_to_run() {
    let done = Job::new(&json!([
        with("exit 3", json!({"continue_on_error": "true"})),
        run("false | true; echo fine"),
        json!({"action": {"run": {"script": "false | true; echo no", "shell": "bash"}}}),
        run("echo no"),
        with(
            "echo ${GITHUB_ACTION}; kill -9 $$",
            json!({"condition": "always()", "id": "x"})
        ),
        with("echo last", json!({"condition": "failure()"})),
        with("echo no", json!({"condition": "cancelled()"})),
    ]))
    .run();
    let expected = [
        "##[error]The step ended with exit code 3.",
        "fine",
        "##[error]The step ended with exit code 1.",
        "x",
        "##[error]Signal 9 ended the step.",
        "last",
    ];
    assert_eq!(printed(&done), expected);
    let outcomes = [
        "IgnoredFailure",
        "Success",
        "Failure",
        "Skipped",
        "Failure",
        "Success",
        "Skipped",
    ];
    assert_eq!(done.outcomes, outcomes);
    assert_eq!(
        (done.end.result, done.end.message),
        (JobResult::Failure, None)
    );
}

#[test]
fn conf_ci_05_mistakes_in_what_a_step_leaves_fail_it() {
    let long = "head -c 2000 /dev/zero | tr '\\0' x >> $GITHUB_OUTPUT";
    for (script, why) in [
        (
            "echo a >> $GITHUB_OUTPUT",
            "`$GITHUB_OUTPUT`, line 1: expected `name=value`",
        ),
        (
            "echo PATH_X >> $GITHUB_ENV",
            "`$GITHUB_ENV`, line 1: expected `name=value`",
        ),
        (
            "echo GITHUB_SHA=1 >> $GITHUB_ENV",
            "`$GITHUB_ENV`, a step can't set `GITHUB_SHA`",
        ),
        (
            long,
            "The step wrote more than 1000 bytes to `$GITHUB_OUTPUT`.",
        ),
        (
            "printf '\\377' > $GITHUB_PATH",
            "`$GITHUB_PATH` isn't UTF-8.",
        ),
        (
            "rm $GITHUB_ENV; mkfifo $GITHUB_ENV",
            "ROOT/temp/step-0-env: this isn't a file",
        ),
    ] {
        let done = Job::new(&json!([run(script)])).run();
        assert_eq!(printed(&done), [format!("##[error]{why}")], "{script}");
        assert_eq!(done.end.result, JobResult::Failure, "{script}");
    }
}

#[test]
fn conf_ci_01_a_cancelled_job_still_cleans_up() {
    let mut job = Job::new(&json!([
        run("trap 'echo asked; exit 0' TERM; echo on; sleep 30 & wait"),
        run("echo no"),
        with(
            "echo cleaned; sleep 0.3; echo up",
            json!({"condition": "always()"})
        ),
        with("echo no", json!({"condition": "failure()"})),
    ]));
    job.cancel_after = Some(Duration::from_millis(500));
    let done = job.run();
    assert_eq!(printed(&done), ["on", "asked", "cleaned", "up"]);
    assert_eq!(
        done.outcomes,
        ["Cancelled", "Skipped", "Success", "Skipped"]
    );
    assert_eq!(done.end.result, JobResult::Cancelled);
    assert!(done.took < Duration::from_secs(8));
}

#[test]
fn conf_ci_01_steps_and_jobs_have_a_time_limit() {
    let short = json!({"timeout_minutes": "0.005", "continue_on_error": "true"});
    let mut job = Job::new(&json!([
        with("echo a; sleep 30", short),
        run("echo b; sleep 30"),
        run("echo no"),
        with("echo c", json!({"condition": "failure()"})),
    ]));
    job.limit = Duration::from_millis(1500);
    let done = job.run();
    let expected = [
        "a",
        "##[error]The step was stopped after 0 s, its `timeout-minutes`.",
        "b",
        "##[error]The job has used up its time.",
        "c",
    ];
    assert_eq!(printed(&done), expected);
    assert_eq!(
        done.outcomes,
        ["IgnoredFailure", "Failure", "Skipped", "Success"]
    );
    let late = "The job took longer than the 1 min that it may take.";
    assert_eq!(done.end.message.as_deref(), Some(late));
    assert_eq!(done.end.result, JobResult::Failure);
}
