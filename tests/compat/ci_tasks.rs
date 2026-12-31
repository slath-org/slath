// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runners get jobs.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::{GitClient, TestServer};

use crate::ci_runners::{DEMO, call, registration, runner};
use crate::ci_runs::{clone, commit, go_on, settled};
use crate::work_orders::World;

/// Requests that get no job end soon.
const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

/// A runner of alice/demo that differs from the usual one in `with`;
/// returns its credential.
pub(crate) fn register(w: &World, with: &Value) -> String {
    let mut request = runner(&registration(&w.s, &w.alice, DEMO));
    for (field, value) in with.as_object().unwrap() {
        request[field] = value.clone();
    }
    let r = call(&w.s, "/api/runner/v1/register", None, &request);
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["credential"].as_str().unwrap().to_owned()
}

fn ask(s: &TestServer, credential: &str) -> Resp {
    ask_from(s, credential, None)
}

/// Asks for a job from the machine with this name.
pub(crate) fn ask_from(s: &TestServer, credential: &str, machine: Option<&str>) -> Resp {
    let body = json!({"version": "0.5.1", "free": 1, "machine": machine});
    call(s, "/api/runner/v1/tasks/next", Some(credential), &body)
}

/// The job that a runner gets, or null.
pub(crate) fn next(s: &TestServer, credential: &str) -> Value {
    let r = ask(s, credential);
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["task"].clone()
}

pub(crate) fn name(task: &Value) -> &str {
    task["job"]["name"].as_str().unwrap_or("-")
}

pub(crate) fn push(w: &World, git: &GitClient, dir: &Path, workflow: &str) {
    if !dir.exists() {
        clone(w, git, dir);
    }
    commit(git, dir, &[(".slath/workflows/ci.yml", workflow)]);
    git.ok(dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
}

const THREE: &str = "\
on: push
jobs:
  a: {runs-on: linux, steps: [{run: a}]}
  b: {runs-on: linux, steps: [{run: b}]}
  c: {runs-on: linux, steps: [{run: c}]}
";

#[test]
fn conf_ci_02_each_job_goes_to_one_runner() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runners: Vec<_> = (0..6).map(|_| register(&w, &json!({}))).collect();
    push(&w, &git, &tmp.path().join("work"), THREE);
    let mut got: Vec<Value> = std::thread::scope(|scope| {
        let asked: Vec<_> = runners
            .iter()
            .map(|runner| scope.spawn(|| next(&w.s, runner)))
            .collect();
        asked.into_iter().map(|t| t.join().unwrap()).collect()
    });
    got.retain(|task| !task.is_null());
    let mut names: Vec<_> = got.iter().map(name).collect();
    names.sort_unstable();
    assert_eq!(names, ["a", "b", "c"]);
    for field in ["id", "token"] {
        let mut different: Vec<_> = got.iter().map(|task| task[field].as_str()).collect();
        different.sort_unstable();
        different.dedup();
        assert_eq!(different.len(), 3, "{field}");
    }
    let state = "SELECT string_agg(concat_ws(' ', state, attempt, runner_id IS NOT NULL,
                 started_at IS NOT NULL), ', ') FROM ci_jobs";
    let all = "running 1 t t, running 1 t t, running 1 t t";
    assert_eq!(w.s.db.query_one(state), all);
    // Neither is a token readable in the database.
    let token = got[0]["token"].as_str().unwrap();
    let found = "SELECT count(*)::text FROM ci_jobs j WHERE j::text LIKE";
    assert_eq!(w.s.db.query_one(&format!("{found} '%{token}%'")), "0");
}

#[test]
fn conf_ci_02_a_waiting_runner_gets_a_job_at_once() {
    let w = World::start_with("[ci]\nenabled = true\n");
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| (next(&w.s, &runner), Instant::now()));
        std::thread::sleep(Duration::from_secs(1));
        push(&w, &git, &tmp.path().join("work"), THREE);
        // Here all work of the push is done, the queuing included.
        let queued = Instant::now();
        let (task, at) = asked.join().unwrap();
        assert_eq!(name(&task), "a");
        assert!(at.saturating_duration_since(queued) < Duration::from_secs(3));
    });
    let seen = "SELECT version || ' ' || (last_seen_at IS NOT NULL) FROM runners";
    assert_eq!(w.s.db.query_one(seen), "0.5.1 true");
}

/// So a runner can be checked beside one that works.
#[test]
fn a_runner_without_a_free_place_only_learns_whether_it_is_known() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), THREE);
    let known = "SELECT concat(last_seen_at, ' ', version) FROM runners";
    let before = w.s.db.query_one(known);
    let check = |credential: &str| {
        let body = json!({"version": "0.5.2", "free": 0});
        call(&w.s, "/api/runner/v1/tasks/next", Some(credential), &body)
    };
    let r = check(&runner);
    assert_eq!((r.status, &r.json()["task"]), (200, &Value::Null));
    assert_eq!(check("slr_unknown").status, 401);
    assert_eq!(w.s.db.query_one(known), before);
    assert_eq!(name(&next(&w.s, &runner)), "a");
}

#[test]
fn conf_ci_02_waiting_runners_do_not_keep_the_server_from_stopping() {
    let mut w = World::start_with("[ci]\nenabled = true\n");
    let runner = register(&w, &json!({}));
    let mut client = w.s.client();
    let asked = std::thread::spawn(move || {
        let body = json!({"version": "0.5.1", "free": 1});
        let version = [("slath-runner-protocol", "1")];
        let path = "/api/runner/v1/tasks/next";
        client.api_with("POST", path, Some(&runner), Some(&body), &version)
    });
    std::thread::sleep(Duration::from_secs(1));
    let start = Instant::now();
    w.s.terminate();
    assert!(start.elapsed() < Duration::from_secs(10));
    let r = asked.join().unwrap();
    assert_eq!((r.status, r.json()), (200, json!({"task": null})));
}

#[test]
fn conf_ci_02_a_task_has_what_the_job_needs() {
    const NEEDS: &str = "\
on: push
env: {ALL: '1'}
jobs:
  build: {runs-on: linux, outputs: {x: '${{ steps.s.outputs.x }}'}, steps: [{id: s, run: b}]}
  test:
    needs: build
    strategy: {matrix: {os: [a]}}
    runs-on: linux
    timeout-minutes: 7
    steps: [{run: 'echo $X', env: {X: '${{ needs.build.outputs.x }}'}}]
";
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), NEEDS);
    let build = next(&w.s, &runner);
    assert_eq!(name(&build), "build");
    assert_eq!(build["trust"], "trusted");
    assert_eq!(build["contexts"]["needs"], json!({}));
    assert_eq!(build["contexts"]["matrix"], Value::Null);
    w.s.db.execute(
        "UPDATE ci_jobs SET state = 'success', finished_at = now(), outputs = '{\"x\": \"7\"}'",
    );
    go_on(&w.s, 1);
    settled(&w.s);
    let test = next(&w.s, &runner);
    assert_eq!(name(&test), "test (a)");
    let contexts = &test["contexts"];
    let needs = json!({"build": {"result": "success", "outputs": {"x": "7"}}});
    assert_eq!(contexts["needs"], needs);
    assert_eq!(contexts["matrix"], json!({"os": "a"}));
    assert_eq!(contexts["strategy"]["job-total"], json!(1));
    let github = &contexts["github"];
    assert_eq!(github["job"], "test");
    assert_eq!(github["run_number"], "1");
    // Only `slath` has what other systems don't know.
    let mut slath = contexts["slath"].clone();
    let own = slath.as_object_mut().unwrap();
    let of_change = ["changed_tests", "without_change"].map(|key| own.remove(key));
    assert_eq!(of_change, [Some(json!([])), Some(json!(false))]);
    assert_eq!(&slath, github);
    assert_eq!(test["limits"]["seconds"], 420);
    assert_eq!(test["secrets"], json!({}));
    let env = &test["job"]["steps"][0]["env"][0];
    assert_eq!(env["value"], "${{ needs.build.outputs.x }}");
    assert!(test["token"].as_str().unwrap().starts_with("slath_job_"));
}

#[test]
fn conf_ci_09_runners_get_only_jobs_that_are_theirs() {
    const LABELS: &str = "\
on: push
jobs:
  gpu: {runs-on: [linux, gpu], steps: [{run: x}]}
";
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), LABELS);
    // Every label must be there.
    assert!(next(&w.s, &register(&w, &json!({"labels": ["linux"]}))).is_null());
    let labels = json!(["gpu", "linux", "big"]);
    // One of another repository.
    let r = w.s.client().api(
        "POST",
        "/api/v1/repos",
        Some(&w.alice),
        Some(&json!({"namespace": "alice", "name": "other", "visibility": "private"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let other = "/api/v1/repos/alice/other/ci/runners/registration-token";
    let mut request = runner(&registration(&w.s, &w.alice, other));
    request["labels"] = labels.clone();
    let r = call(&w.s, "/api/runner/v1/register", None, &request);
    let elsewhere = r.json()["credential"].as_str().unwrap().to_owned();
    assert!(next(&w.s, &elsewhere).is_null());

    // Code that nobody has vouched for goes only to those that accept it,
    // and never to a host, whatever the runner's settings say.
    w.s.db.execute("UPDATE ci_jobs SET trust = 'external'");
    let container = register(&w, &json!({"labels": labels, "name": "container"}));
    let host = register(
        &w,
        &json!({"labels": labels, "name": "host", "mode": "host"}),
    );
    assert!(next(&w.s, &container).is_null());
    assert!(next(&w.s, &host).is_null());
    w.s.db.execute(
        "ALTER TABLE runners DROP CONSTRAINT runners_check;
         UPDATE runners SET accepts_external = true",
    );
    assert!(next(&w.s, &elsewhere).is_null());
    assert!(next(&w.s, &host).is_null());
    // Nor to one that's switched off.
    w.s.db.execute("UPDATE runners SET is_disabled = true");
    assert!(next(&w.s, &container).is_null());
    w.s.db.execute("UPDATE runners SET is_disabled = false");
    let task = next(&w.s, &container);
    assert_eq!((name(&task), &task["trust"]), ("gpu", &json!("external")));

    // One that's gone is told so.
    w.s.db.execute("DELETE FROM runners WHERE name = 'host'");
    assert_eq!(ask(&w.s, &host).status, 401);
    assert_eq!(ask(&w.s, &w.alice).status, 401);
}

#[test]
fn conf_ci_02_an_ephemeral_runner_gets_one_job() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"ephemeral": true}));
    push(&w, &git, &tmp.path().join("work"), THREE);
    assert_eq!(name(&next(&w.s, &runner)), "a");
    assert!(next(&w.s, &runner).is_null());
}

#[test]
fn conf_ci_01_repositories_and_matrices_share_runners() {
    const MATRIX: &str = "\
on: push
jobs:
  m:
    strategy: {max-parallel: 1, matrix: {n: [1, 2]}}
    runs-on: linux
    steps: [{run: x}]
  o: {runs-on: linux, steps: [{run: x}]}
  p: {runs-on: linux, steps: [{run: x}]}
";
    let config = CONFIG.replace("true\n", "true\nmax_concurrent_per_repo = 2\n");
    let w = World::start_with(&config);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), MATRIX);
    let end = |name: &str| {
        w.s.db.execute(&format!(
            "UPDATE ci_jobs SET state = 'success', finished_at = now() WHERE name = '{name}'"
        ));
    };
    assert_eq!(name(&next(&w.s, &runner)), "m (1)");
    // `m (2)` waits for `m (1)`.
    assert_eq!(name(&next(&w.s, &runner)), "o");
    // The repository has its two.
    assert!(next(&w.s, &runner).is_null());
    end("o");
    assert_eq!(name(&next(&w.s, &runner)), "p");
    end("m (1)");
    assert_eq!(name(&next(&w.s, &runner)), "m (2)");
}
