// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What runners report about their jobs, twice, late, or not at all.

use serde_json::{Value, json};
use slath_tests::server::{GitClient, TestServer, slath_bin};

use crate::ci_runners::call;
use crate::ci_runs::settled;
use crate::ci_tasks::{name, next, push, register};
use crate::fork_merge_requests::eventually;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const ONE: &str = "\
name: CI
on: push
jobs: {a: {runs-on: linux, steps: [{run: x}, {run: y}]}}
";

/// Sends a report and returns the row that the server expects next, and
/// what the runner is to do.
pub(crate) fn report(s: &TestServer, runner: &str, task: &Value, report: &Value) -> (u64, String) {
    let path = format!(
        "/api/runner/v1/tasks/{}/report",
        task["id"].as_str().unwrap()
    );
    let r = call(s, &path, Some(runner), report);
    assert_eq!(r.status, 200, "{}", r.body);
    let answer = r.json();
    let then = answer["then"].as_str().unwrap().to_owned();
    (answer["next_row"].as_u64().unwrap(), then)
}

fn rows(texts: &[&str]) -> Value {
    let row = |text: &&str| json!({"at_ms": 5, "step": 0, "text": text});
    texts.iter().map(row).collect()
}

pub(crate) fn end(result: &str) -> Value {
    json!({"from": 0, "end": {"result": result, "message": null}})
}

fn jobs(s: &TestServer) -> String {
    settled(s);
    s.db.query_one(
        "SELECT string_agg(concat_ws(' ', c.name, c.state, c.attempt, r.state), ', '
             ORDER BY r.number, c.position)
         FROM ci_jobs c JOIN workflow_runs r ON r.id = c.run_id",
    )
}

fn answer(next_row: u64, then: &str) -> (u64, String) {
    (next_row, then.to_owned())
}

#[test]
fn conf_ci_02_reports_can_come_twice() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let send = |body: Value| report(&w.s, &runner, &task, &body);
    let started = json!([{"step": 0, "state": {"running": {"started_ms": 1}}}]);
    let first = json!({"from": 0, "rows": rows(&["a", "b", "c"]), "steps": started});
    assert_eq!(send(first.clone()), answer(3, "continue"));
    assert_eq!(send(first), answer(3, "continue"));
    // This one doesn't know that the server has `c`.
    let more = json!({"from": 2, "rows": rows(&["c", "d"])});
    assert_eq!(send(more), answer(4, "continue"));
    // Rows are missing before this one, so nothing of it counts.
    let late = json!({"from": 9, "rows": rows(&["x"]), "end": {"result": "success"}});
    assert_eq!(send(late), answer(4, "continue"));
    let path = format!(
        "/api/runner/v1/tasks/{}/report",
        task["id"].as_str().unwrap()
    );
    let wrong = json!({"from": 4, "rows": [{"at_ms": 5, "step": 7, "text": "x"}]});
    assert_eq!(call(&w.s, &path, Some(&runner), &wrong).status, 422);
    assert_eq!(jobs(&w.s), "a running 1 running");

    // Only the first end counts.
    let last = json!({"from": 4, "rows": rows(&["e"]), "end": {"result": "success"}});
    assert_eq!(send(last.clone()), answer(5, "continue"));
    assert_eq!(send(last), answer(5, "continue"));
    let other = json!({"from": 5, "rows": rows(&["f"]), "end": {"result": "failure"}});
    assert_eq!(send(other), answer(5, "continue"));
    assert_eq!(jobs(&w.s), "a success 1 success");
    let logs = w.s.data_dir().join("ci/logs");
    let run = std::fs::read_dir(logs).unwrap().next().unwrap().unwrap();
    let files = std::fs::read_dir(run.path()).unwrap();
    let mut files = files.map(|file| file.unwrap().path());
    let log = files.find(|path| path.extension().is_some_and(|e| e == "log"));
    let log = std::fs::read_to_string(log.unwrap()).unwrap();
    assert_eq!(log, "a\nb\nc\nd\ne\n");
    let left = "SELECT count(*)::text FROM ci_jobs WHERE token_hash IS NOT NULL";
    assert_eq!(w.s.db.query_one(left), "0");
}

#[test]
fn conf_ci_02_nobody_else_reports_about_a_job() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (runner, other) = (register(&w, &json!({})), register(&w, &json!({})));
    push(&w, &git, &dir, ONE);
    let first = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let task = next(&w.s, &runner);
    push(&w, &git, &dir, &ONE.replace("run: y", "run: z"));
    let second = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let success = end("success");
    assert_eq!(report(&w.s, &other, &task, &success), answer(0, "drop"));
    for id in ["x", "0192f1a2-3b4c-7d5e-8f60-718293a4b5c6"] {
        let unknown = json!({"id": id});
        assert_eq!(report(&w.s, &runner, &unknown, &success), answer(0, "drop"));
    }
    assert_eq!(jobs(&w.s), "a running 1 running, a queued 0 running");
    report(&w.s, &runner, &task, &success);
    assert_eq!(jobs(&w.s), "a success 1 success, a queued 0 running");
    // The success belongs to the commit that ran, not to the newest.
    for (commit, state) in [(&first, "success"), (&second, "pending")] {
        let r = w.api(
            &w.alice,
            "GET",
            &format!("/commits/{commit}/statuses"),
            None,
        );
        assert_eq!(r.json()[0]["state"], state, "{}", r.body);
    }
}

#[test]
fn conf_ci_02_a_silent_runner_loses_its_job() {
    let config = CONFIG.replace("true\n", "true\ntask_idle_timeout = \"3s\"\n");
    let w = World::start_with(&config);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (runner, other) = (register(&w, &json!({})), register(&w, &json!({})));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    assert_eq!(name(&task), "a");
    // Nothing of it had started, so another one gets it.
    let mut again = Value::Null;
    eventually(&w.s, "nobody gets the lost job", || {
        again = next(&w.s, &other);
        !again.is_null()
    });
    assert_ne!(again["id"], task["id"]);
    assert_ne!(again["token"], task["token"]);
    let success = end("success");
    assert_eq!(report(&w.s, &runner, &task, &success), answer(0, "drop"));
    assert_eq!(jobs(&w.s), "a running 2 running");
    // This time it had, or it has been lost twice.
    eventually(&w.s, "the job runs forever", || {
        jobs(&w.s) == "a error 2 failure"
    });
    assert_eq!(report(&w.s, &other, &again, &success), answer(0, "drop"));
    assert_eq!(jobs(&w.s), "a error 2 failure");
    // The check says so, too.
    let why = "The runner stopped reporting.";
    for query in [
        "SELECT message FROM ci_jobs",
        "SELECT description FROM commit_statuses ORDER BY created_at DESC LIMIT 1",
    ] {
        assert_eq!(w.s.db.query_one(query), why);
    }
}

#[test]
fn conf_ci_02_a_job_that_had_started_is_not_repeated() {
    let config = CONFIG.replace("true\n", "true\ntask_idle_timeout = \"3s\"\n");
    let w = World::start_with(&config);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"ephemeral": true}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let started = json!([{"step": 0, "state": {"running": {"started_ms": 1}}}]);
    report(&w.s, &runner, &task, &json!({"from": 0, "steps": started}));
    eventually(&w.s, "the job runs forever", || {
        jobs(&w.s) == "a error 1 failure"
    });
    // It was there for one job.
    assert_eq!(w.s.db.query_one("SELECT count(*)::text FROM runners"), "0");
}

#[test]
fn conf_ci_02_a_runner_for_one_job_whose_machine_is_gone_is_forgotten() {
    let config = CONFIG.replace("true\n", "true\ntask_idle_timeout = \"3s\"\n");
    let w = World::start_with(&config);
    for (name, is_for_one, days) in [("old", true, 2), ("new", true, 0), ("usual", false, 2)] {
        register(&w, &json!({"name": name, "ephemeral": is_for_one}));
        w.s.db.execute(&format!(
            "UPDATE runners SET last_seen_at = now() - {days} * interval '1 day'
             WHERE name = '{name}'"
        ));
    }
    let left = "SELECT string_agg(name, ' ' ORDER BY name) FROM runners";
    eventually(&w.s, "it's never forgotten", || {
        w.s.db.query_one(left) == "new usual"
    });
}

#[test]
fn conf_ci_02_a_runner_learns_that_its_job_is_cancelled() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"ephemeral": true}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let nothing = json!({"from": 0});
    assert_eq!(
        report(&w.s, &runner, &task, &nothing),
        answer(0, "continue")
    );
    let r = w.api(&w.alice, "POST", "/runs/1/cancel", None);
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(report(&w.s, &runner, &task, &nothing), answer(0, "cancel"));
    assert_eq!(jobs(&w.s), "a running 1 running");
    report(&w.s, &runner, &task, &end("cancelled"));
    assert_eq!(jobs(&w.s), "a cancelled 1 cancelled");
    let path = "/api/runner/v1/tasks/next";
    let body = json!({"version": "0.5.0", "free": 1});
    assert_eq!(call(&w.s, path, Some(&runner), &body).status, 401);
}

#[test]
fn conf_ci_02_a_job_goes_on_when_the_server_was_away() {
    let config = CONFIG.replace("true\n", "true\ntask_idle_timeout = \"6s\"\n");
    let mut w = World::start_with(&config);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let first = json!({"from": 0, "rows": rows(&["a"])});
    assert_eq!(report(&w.s, &runner, &task, &first), answer(1, "continue"));
    w.s.stop();
    std::thread::sleep(std::time::Duration::from_secs(7));
    w.s.start_again(&slath_bin()).unwrap();
    // The job isn't taken away before its runner can report again.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let more = json!({"from": 1, "rows": rows(&["b"]), "end": {"result": "success"}});
    assert_eq!(report(&w.s, &runner, &task, &more), answer(2, "continue"));
    assert_eq!(jobs(&w.s), "a success 1 success");
}
