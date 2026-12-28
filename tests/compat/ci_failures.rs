// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Why CI jobs failed, as agents read it in one call.

use serde_json::{Value, json};
use slath_tests::server::{GitClient, TestServer};

use crate::agent_waits::ends;
use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{next, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n\
[limits]\nci_task_wait = \"1s\"\nfailure_log_lines = 3\nagent_wait = \"5s\"\nfailure_log_bytes = \"40\"\n";

const WORKFLOW: &str = "\
name: Checks
on: push
jobs:
  test: {runs-on: linux, steps: [{run: make}, {name: Test it, run: make test}, {run: echo}]}
  lint: {runs-on: linux, steps: [{run: lint}]}
  fine: {runs-on: linux, steps: [{run: x}]}
";

/// A merge request whose branch has this workflow, and its head. Nobody
/// requires a check.
fn proposed(w: &World, git: &GitClient, workflow: &str) -> (String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("work");
    clone(w, git, &dir);
    commit(git, &dir, &[("README", "x")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    commit(git, &dir, &[(".slath/workflows/ci.yml", workflow)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let body = json!({"title": "Add checks", "source_branch": "topic"});
    let r = w.api(&w.bob, "POST", "/merge-requests", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
    settled(&w.s);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    (format!("/merge-requests/{}", r.json()["number"]), head)
}

/// Fails the next job in this step, from 0, after it has printed these.
pub(crate) fn fail(
    s: &TestServer,
    runner: &str,
    (step, code): (u32, Option<i32>),
    printed: &[&str],
) {
    let task = next(s, runner);
    let row = |step: u32, text: &str| json!({"at_ms": 5, "step": step, "text": text});
    let ended = |step: u32, outcome: &str, code: Option<i32>| {
        let mut state = json!({"started_ms": 0, "took_ms": 5, "outcome": outcome});
        if let Some(code) = code {
            state["exit_code"] = json!(code);
        }
        json!({"step": step, "state": {"finished": state}})
    };
    let mut rows: Vec<Value> = (0..step).map(|step| row(step, "earlier")).collect();
    rows.extend(printed.iter().map(|text| row(step, text)));
    let mut steps: Vec<Value> = (0..step).map(|step| ended(step, "success", None)).collect();
    steps.push(ended(step, "failure", code));
    let end = json!({"result": "failure", "message": null});
    let all = json!({"from": 0, "rows": rows, "steps": steps, "end": end});
    report(s, runner, &task, &all);
    settled(s);
}

fn get(w: &World, path: &str) -> Value {
    let r = w.api(&w.carol, "GET", path, None);
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    r.json()
}

#[test]
fn conf_ci_18_a_failed_job_says_which_step_and_why() {
    let w = World::start_with(CONFIG);
    let git = GitClient::new();
    let runner = register(&w, &json!({}));
    let (mr, head) = proposed(&w, &git, WORKFLOW);
    let failed = || get(&w, &format!("{mr}/iteration"))["failed_jobs"].clone();
    assert_eq!(failed(), json!([]));

    // The runner has masked the secret. Colors would only cost room.
    let printed = [
        "one",
        "two",
        "token=***",
        "\u{1b}[31mFAILED\u{1b}[0m a::b",
        "##[error]code 101",
    ];
    // Who waits for news gets this, although other jobs still wait.
    ends(
        &w,
        &w.carol,
        &format!("{mr}/iteration"),
        "a failed job",
        || {
            fail(&w.s, &runner, (1, Some(101)), &printed);
        },
    );
    let api = "/api/v1/repos/alice/demo";
    let test = json!({
        "untrusted_content": true,
        "origin": "code",
        "run": 1,
        "job": "test",
        "context": "ci/Checks/test",
        "state": "failure",
        "message": null,
        "step": {"number": 2, "name": "Test it", "exit_code": 101},
        "log": {
            "text": "token=***\nFAILED a::b\n##[error]code 101\n",
            "lines_left_out": 2,
            "next": format!("{api}/runs/1/jobs/test/log.txt?step=2"),
        },
    });
    assert_eq!(failed(), json!([test]));
    // Nobody requires these checks, and so they block nothing.
    let iteration = get(&w, &format!("{mr}/iteration"));
    assert_eq!(iteration["failing_checks"], json!([]));

    // Only whole lines, but the end of one that is too long. A step can
    // also fail without a code.
    let long = format!("{}end", "ä".repeat(40));
    fail(&w.s, &runner, (0, None), &["one", &long]);
    let lint = failed()[0].clone();
    let step = json!({"number": 1, "name": "Run lint", "exit_code": null});
    assert_eq!((&lint["job"], &lint["step"]), (&json!("lint"), &step));
    let text = lint["log"]["text"].as_str().unwrap();
    assert!(text.ends_with("ääend\n") && text.len() <= 40, "{text}");
    assert_eq!(lint["log"]["lines_left_out"], 1);

    // The third one passes, and the commit has the same list.
    let task = next(&w.s, &runner);
    report(&w.s, &runner, &task, &end("success"));
    settled(&w.s);
    let list = format!("/commits/{head}/failed-jobs");
    assert_eq!(get(&w, &list)["items"], json!([lint, test]));
    let first = get(&w, &format!("{list}?limit=1"));
    assert_eq!(first["items"], json!([lint]));
    let next_page = format!("{list}?cursor={}", first["next_cursor"].as_str().unwrap());
    assert_eq!(get(&w, &next_page)["items"], json!([test]));

    // So does the state of the merge request.
    let state = get(&w, &format!("{mr}/state"));
    let items = state["items"].as_array().unwrap().iter();
    let jobs: Vec<_> = items.filter(|item| item["kind"] == "failed_job").collect();
    assert_eq!(jobs.len(), 2);
    let record = format!("{api}{list}");
    assert_eq!(
        (&jobs[1]["value"], &jobs[1]["record"]),
        (&test, &json!(record))
    );

    // Under a budget they're left out whole, and the answer says so. What
    // changes in CI matters less, so it goes first.
    let mut cut = get(&w, &format!("{mr}/iteration"));
    assert_eq!(cut["ci_changes"].as_array().unwrap().len(), 1);
    cut["failed_jobs"] = json!([lint]);
    cut["ci_changes"] = json!([]);
    cut["omitted"] = json!([
        {"section": "failed_jobs", "returned": 1, "total": 2, "reason": "budget", "next": record},
        {"section": "ci_changes", "returned": 0, "total": 1, "reason": "budget",
            "next": format!("{api}{mr}/ci-changes")},
    ]);
    let most = serde_json::to_string(&cut).unwrap().len();
    let answer = get(&w, &format!("{mr}/iteration?max_bytes={most}"));
    for part in ["failed_jobs", "ci_changes", "omitted"] {
        assert_eq!(answer[part], cut[part], "{part}");
    }

    // Whoever can't read the log learns nothing, not even that there is one.
    let dave = crate::work_orders::token(&w.s, "dave", &["repo:read"]);
    for path in [list, format!("{mr}/iteration"), format!("{mr}/state")] {
        assert_eq!(w.api(&dave, "GET", &path, None).status, 404, "{path}");
    }
}

#[test]
fn conf_ci_18_only_what_still_counts_is_a_failure() {
    let w = World::start_with(CONFIG);
    let git = GitClient::new();
    let runner = register(&w, &json!({}));
    let workflow = "name: One\non: push\njobs: {a: {runs-on: linux, steps: [{run: x}]}}\n";
    let (_, head) = proposed(&w, &git, workflow);
    let list = format!("/commits/{head}/failed-jobs");
    let failed = || get(&w, &list)["items"].clone();
    // The runner has given up without a step that failed.
    let task = next(&w.s, &runner);
    let end_with = json!({"from": 0, "rows": [{"at_ms": 1, "step": null, "text": "no room"}],
        "end": {"result": "error", "message": "The disk is full."}});
    report(&w.s, &runner, &task, &end_with);
    settled(&w.s);
    let found = failed()[0].clone();
    assert_eq!(found["message"], "The disk is full.");
    assert_eq!(
        (&found["state"], &found["step"]),
        (&json!("error"), &json!(null))
    );
    let next_log = "/api/v1/repos/alice/demo/runs/1/jobs/a/log.txt";
    let log = json!({"text": "no room\n", "lines_left_out": 0, "next": next_log});
    assert_eq!(found["log"], log);

    // It passes when it runs again.
    let r = w.api(
        &w.alice,
        "POST",
        "/runs/1/rerun",
        Some(json!({"jobs": "failed"})),
    );
    assert!(r.status < 300, "{}", r.body);
    settled(&w.s);
    let task = next(&w.s, &runner);
    report(&w.s, &runner, &task, &end("success"));
    settled(&w.s);
    assert_eq!(failed(), json!([]));
}

#[test]
fn conf_ci_18_a_workflow_that_cannot_start_says_why() {
    let w = World::start_with(CONFIG);
    let git = GitClient::new();
    let broken = "name: One\non: push\njobs: {a: {runs-on: linux, steps: [{run: x, needs: y}]}}\n";
    let (mr, _) = proposed(&w, &git, broken);
    let failed = get(&w, &format!("{mr}/iteration"))["failed_jobs"].clone();
    let failed = failed.as_array().unwrap();
    assert_eq!(failed.len(), 1, "{failed:?}");
    let (job, log) = (&failed[0]["job"], &failed[0]["log"]);
    assert!(job.is_null() && log.is_null(), "{failed:?}");
    assert!(failed[0]["message"].is_string(), "{failed:?}");
}
