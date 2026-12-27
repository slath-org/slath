// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A run that has ended runs again as another attempt, and the earlier ones
//! stay to be read.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_artifacts::Work;
use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
use crate::ci_runs::settled;
use crate::ci_tasks::{name, next, push, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n\
    ci_attempts_per_run = 3\n";

const WORKFLOW: &str = "\
name: CI
on: push
jobs:
  build:
    runs-on: linux
    outputs: {version: \"${{ steps.v.outputs.version }}\"}
    steps: [{id: v, run: x}]
  test:
    needs: build
    runs-on: linux
    steps: [{run: x, env: {PLACE: \"${{ vars.PLACE }}\"}}]
  deploy: {needs: [build, test], runs-on: linux, steps: [{run: x}]}
  lint: {runs-on: linux, steps: [{run: x}]}
";

fn again(w: &World, who: &str, run: u32, jobs: &str) -> Resp {
    let r = w.api(
        who,
        "POST",
        &format!("/runs/{run}/rerun"),
        Some(json!({"jobs": jobs})),
    );
    settled(&w.s);
    r
}

/// Each job of a run with its state and the attempt that ran it.
fn jobs(w: &World, query: &str) -> Vec<String> {
    settled(&w.s);
    let run = w.api(&w.alice, "GET", &format!("/runs/1{query}"), None);
    assert_eq!(run.status, 200, "{}", run.body);
    let run = run.json();
    let jobs = run["jobs"].as_array().unwrap().iter();
    let told = jobs.map(|job| {
        let attempt = job["tasks"][0]["attempt"].as_i64().unwrap_or(0);
        format!(
            "{} {} {attempt}",
            job["id"].as_str().unwrap(),
            job["state"].as_str().unwrap()
        )
    });
    let mut all = vec![format!(
        "{} {}",
        run["attempt"],
        run["state"].as_str().unwrap()
    )];
    all.extend(told);
    all
}

/// Takes the next job, prints its name, and ends it.
fn work(w: &World, runner: &str, result: &str) -> Value {
    let task = next(&w.s, runner);
    let row = json!({"at_ms": 1, "step": 0, "text": format!("{} {result}", name(&task))});
    let outputs = json!({"version": "1.2"});
    let ended = json!({"from": 0, "rows": [row],
        "end": {"result": result, "message": null, "outputs": outputs}});
    report(&w.s, runner, &task, &ended);
    settled(&w.s);
    task
}

/// The descriptions of a check's statuses, the first one first.
fn told(w: &World, context: &str) -> String {
    w.s.db.query_one(&format!(
        "SELECT string_agg(concat_ws(': ', state, description), ', ' ORDER BY created_at, id)
         FROM commit_statuses WHERE context = '{context}'"
    ))
}

#[test]
fn conf_ci_24_failed_jobs_run_again_and_the_rest_counts() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let place = |name: &str| {
        let value = Some(json!({"value": name}));
        let r = w.api(&w.alice, "PUT", "/ci/variables/PLACE", value);
        assert_eq!(r.status, 204, "{}", r.body);
    };
    place("here");
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);

    // `build` makes an artifact, and `test` fails.
    let task = next(&w.s, &runner);
    assert_eq!(name(&task), "build");
    assert_eq!(again(&w, &w.alice, 1, "all").status, 409, "it still runs");
    let build = Work {
        w: &w,
        runner: &runner,
        task: task.clone(),
    };
    assert_eq!(build.keep("app", b"the app", &[]).status, 200);
    let ended = json!({"from": 0, "end": {"result": "success", "message": null,
        "outputs": {"version": "1.2"}}});
    report(&w.s, &runner, &task, &ended);
    settled(&w.s);
    assert_eq!(name(&work(&w, &runner, "success")), "lint");
    let test = work(&w, &runner, "failure");
    let github = &test["contexts"]["github"];
    assert_eq!((name(&test), &github["run_attempt"]), ("test", &json!("1")));
    let first = [
        "1 failure",
        "build success 1",
        "test failure 1",
        "deploy skipped 0",
        "lint success 1",
    ];
    assert_eq!(jobs(&w, ""), first);

    assert_eq!(test["contexts"]["vars"], json!({"PLACE": "here"}));
    place("there");

    // Only those that failed or need one that did, with what `build` made.
    let r = again(&w, &w.bob, 1, "failed");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["attempts"][1]["started_by"], "bob");
    let task = next(&w.s, &runner);
    assert_eq!(name(&task), "test");
    let contexts = &task["contexts"];
    assert_eq!(
        contexts["needs"]["build"],
        json!({"result": "success", "outputs": {"version": "1.2"}})
    );
    let github = &contexts["github"];
    assert_eq!(github["run_attempt"], "2");
    assert_eq!(contexts["vars"], json!({"PLACE": "there"}));
    assert_eq!(
        (&github["actor"], &github["triggering_actor"]),
        (&json!("alice"), &json!("bob"))
    );
    let test = Work {
        w: &w,
        runner: &runner,
        task: task.clone(),
    };
    assert_eq!(
        test.keep("app", b"another", &[]).status,
        422,
        "`build` has it"
    );
    assert_eq!(test.keep("report", b"fine", &[]).status, 200);
    report(&w.s, &runner, &task, &end("success"));
    settled(&w.s);
    assert_eq!(name(&work(&w, &runner, "success")), "deploy");
    assert_eq!(next(&w.s, &runner), Value::Null);
    let second = [
        "2 success",
        "build success 1",
        "test success 2",
        "deploy success 2",
        "lint success 1",
    ];
    assert_eq!(jobs(&w, ""), second);
    assert_eq!(jobs(&w, "?attempt=2"), second);

    // The check says that it took two.
    let expected = "pending, failure, pending, success: Passed on attempt 2";
    assert_eq!(told(&w, "ci/CI/test"), expected);
    assert_eq!(told(&w, "ci/CI/build"), "pending, success");

    // The first attempt is as it was, with its log and without what came later.
    assert_eq!(jobs(&w, "?attempt=1"), first);
    let log = |query: &str| {
        w.api(
            &w.alice,
            "GET",
            &format!("/runs/1/jobs/test/log.txt{query}"),
            None,
        )
    };
    assert_eq!(log("?attempt=1").body, "test failure\n");
    assert_eq!(log("").body, "");
    let artifacts = |query: &str| -> Vec<String> {
        let run = w
            .api(&w.alice, "GET", &format!("/runs/1{query}"), None)
            .json();
        let all = run["artifacts"].as_array().unwrap().iter();
        all.map(|a| a["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        (artifacts("?attempt=1"), artifacts("")),
        (
            vec!["app".to_owned()],
            vec!["app".to_owned(), "report".to_owned()]
        )
    );
    for query in ["?attempt=0", "?attempt=3"] {
        assert_eq!(
            w.api(&w.alice, "GET", &format!("/runs/1{query}"), None)
                .status,
            404
        );
        assert_eq!(log(query).status, 404);
    }

    // Nothing failed now, but all can run again, with names that are free.
    assert_eq!(again(&w, &w.alice, 1, "failed").status, 409);
    assert_eq!(again(&w, &w.alice, 1, "all").status, 200);
    let task = next(&w.s, &runner);
    let build = Work {
        w: &w,
        runner: &runner,
        task,
    };
    assert_eq!(build.keep("app", b"another", &[]).status, 200);
    assert_eq!(artifacts(""), ["app"]);
    assert_eq!(artifacts("?attempt=2"), ["app", "report"]);
    assert_eq!(w.api(&w.alice, "POST", "/runs/1/cancel", None).status, 200);
    report(&w.s, &runner, &build.task, &end("cancelled"));
    settled(&w.s);
    let r = again(&w, &w.alice, 1, "all");
    assert!(
        r.status == 409 && r.body.contains("the limit"),
        "{}",
        r.body
    );
    let audited = "SELECT string_agg(concat_ws(' ', data->>'attempt', data->>'jobs'), ', '
                       ORDER BY created_at, id) FROM audit_events WHERE action = 'ci.rerun'";
    assert_eq!(w.s.db.query_one(audited), "2 failed, 3 all");
}

#[test]
fn conf_ci_24_only_people_who_may_write_run_again() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(
        &w,
        &git,
        &tmp.path().join("work"),
        "on: push\njobs:\n  a: {runs-on: linux, steps: [{run: x}]}\n",
    );
    work(&w, &runner, "failure");
    for jobs in ["failed", "all"] {
        assert_eq!(again(&w, &w.carol, 1, jobs).status, 403);
    }
    assert_eq!(again(&w, &w.alice, 1, "some").status, 422);
    assert_eq!(again(&w, &w.alice, 2, "all").status, 404);
    assert_eq!(jobs(&w, ""), ["1 failure", "a failure 1"]);
}

#[test]
fn conf_ci_24_trust_never_rises() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    // Code from outside stays that, whoever runs it again, but it keeps the
    // approval of its commit.
    let workflow = "on: pull_request\njobs:\n  a: {runs-on: linux, steps: [{run: x}]}\n";
    open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
    assert_eq!(w.api(&w.alice, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    work(&w, &runner, "failure");
    let r = again(&w, &w.alice, 1, "failed").json();
    assert_eq!(r["attempts"][1]["trust"], "external", "{r}");
    assert_eq!(work(&w, &runner, "success")["trust"], "external");
}

#[test]
fn conf_ci_24_who_has_left_vouches_for_no_attempt() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    let secret = json!({"value": "it's secret"});
    assert_eq!(
        w.api(&w.alice, "PUT", "/ci/secrets/KEY", Some(secret))
            .status,
        204
    );
    let dir = tmp.path().join("work");
    let workflow = "on: push\njobs:\n  a:\n    runs-on: linux\n    steps: \
        [{run: x, env: {A: \"${{ secrets.KEY }}\"}}]\n";
    crate::ci_runs::clone(&w, &git, &dir);
    crate::ci_runs::commit(&git, &dir, &[(".slath/workflows/ci.yml", workflow)]);
    git.ok(
        &dir,
        &[
            "push",
            "-q",
            &crate::work_orders::url_with(&w, &w.bob),
            "HEAD:topic",
        ],
    );
    settled(&w.s);
    let first = work(&w, &runner, "failure");
    assert_eq!(first["secrets"], json!({"KEY": "it's secret"}));
    let body = Some(json!({"role": "read"}));
    assert!(w.api(&w.alice, "PUT", "/collaborators/bob", body).status < 300);

    // Alice may write, but it's still bob's code.
    let r = again(&w, &w.alice, 1, "failed").json();
    assert_eq!(
        (&r["state"], &r["trust"]),
        (&json!("awaiting_approval"), &json!("external"))
    );
    assert_eq!(next(&w.s, &runner), Value::Null);
    assert_eq!(w.api(&w.alice, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    let second = next(&w.s, &runner);
    assert_eq!(
        (&second["trust"], &second["secrets"]),
        (&json!("external"), &json!({}))
    );
}

#[test]
fn conf_ci_24_a_failure_of_an_earlier_attempt_stops_no_matrix() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let workflow = "on: push\njobs:\n  a:\n    strategy: {matrix: {n: [1, 2]}}\n    \
        runs-on: linux\n    steps: [{run: x}]\n";
    push(&w, &git, &tmp.path().join("work"), workflow);
    work(&w, &runner, "failure");
    let states = || {
        w.s.db.query_one(
            "SELECT string_agg(concat_ws(' ', run_attempt, position, state), ', '
             ORDER BY run_attempt, position) FROM ci_jobs",
        )
    };
    assert_eq!(states(), "1 0 failure, 1 1 cancelled");
    assert_eq!(again(&w, &w.alice, 1, "failed").status, 200);
    work(&w, &runner, "success");
    work(&w, &runner, "success");
    let all = "1 0 failure, 1 1 cancelled, 2 0 success, 2 1 success";
    assert_eq!(states(), all);
    assert_eq!(jobs(&w, "")[0], "2 success");
}

const MATRIX: &str = "\
name: CI
on: push
jobs:
  test:
    strategy: {fail-fast: false, matrix: {n: \"${{ fromJSON(vars.N) }}\"}}
    outputs: {version: \"${{ steps.v.outputs.version }}\"}
    runs-on: linux
    steps: [{id: v, run: x}]
";

/// Which jobs [`MATRIX`] has.
fn set_numbers(w: &World, numbers: &str) {
    let value = Some(json!({"value": numbers}));
    let r = w.api(&w.alice, "PUT", "/ci/variables/N", value);
    assert_eq!(r.status, 204, "{}", r.body);
}

#[test]
fn conf_ci_24_of_a_matrix_only_what_failed_runs_again() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    set_numbers(&w, "[1, 2, 3]");
    push(&w, &git, &tmp.path().join("work"), MATRIX);
    // Takes the next job, which keeps a file and ends like this.
    let work = |result: &str| -> String {
        let task = next(&w.s, &runner);
        let work = Work {
            w: &w,
            runner: &runner,
            task: task.clone(),
        };
        let name = name(&task).to_owned();
        let kept = work.keep(&name, result.as_bytes(), &[]);
        assert_eq!(kept.status, 200, "{}", kept.body);
        let ended = json!({"from": 0, "end": {"result": result, "message": null,
            "outputs": {"version": name}}});
        report(&w.s, &runner, &task, &ended);
        settled(&w.s);
        name
    };
    let states = |query: &str| -> String {
        let run = w.api(&w.alice, "GET", &format!("/runs/1{query}"), None);
        let run = run.json();
        let tasks = run["jobs"][0]["tasks"].as_array().unwrap().iter();
        let tasks = tasks.map(|t| format!("{} {} {}", t["name"], t["state"], t["attempt"]));
        let files = run["artifacts"].as_array().unwrap().len();
        let all: Vec<String> = tasks.collect();
        format!("{}; {files} files", all.join(", ")).replace('"', "")
    };
    for result in ["success", "failure", "success"] {
        work(result);
    }
    let first = "test (1) success 1, test (2) failure 1, test (3) success 1; 3 files";
    assert_eq!(states(""), first);

    // The one job of the file, but not all of it.
    let mut alice = w.s.login("alice", slath_tests::server::PASSWORD);
    let page = alice.get("/alice/demo/runs/1").body;
    assert!(page.contains("Run failed jobs again"), "{page}");
    assert_eq!(again(&w, &w.alice, 1, "failed").status, 200);
    assert_eq!(work("failure"), "test (2)");
    assert_eq!(next(&w.s, &runner), Value::Null);
    let second = "test (1) success 1, test (2) failure 2, test (3) success 1; 3 files";
    assert_eq!(
        (states(""), states("?attempt=1")),
        (second.to_owned(), first.to_owned())
    );

    assert_eq!(again(&w, &w.alice, 1, "failed").status, 200);
    assert_eq!(work("success"), "test (2)");
    let third = "test (1) success 1, test (2) success 3, test (3) success 1; 3 files";
    assert_eq!(states(""), third);
    assert_eq!(states("?attempt=2"), second);
    assert_eq!(told(&w, "ci/CI/test 1"), "pending, success");
    let expected = "pending, failure, pending, failure, pending, success: Passed on attempt 3";
    assert_eq!(told(&w, "ci/CI/test 2"), expected);
    let outputs = "SELECT outputs->>'version' FROM workflow_jobs WHERE replaced_in IS NULL";
    assert_eq!(w.s.db.query_one(outputs), "test (2)");
}

/// What a combination was may have changed with a variable.
#[test]
fn conf_ci_24_what_passed_counts_only_if_it_is_the_same() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    set_numbers(&w, "[1, 2, 3]");
    push(&w, &git, &tmp.path().join("work"), MATRIX);
    for result in ["success", "failure", "success"] {
        work(&w, &runner, result);
    }
    // The first is what it was, the third is another one, and one is new.
    set_numbers(&w, "[1, 2, 4, 3]");
    assert_eq!(again(&w, &w.alice, 1, "failed").status, 200);
    let ran = [(); 3].map(|()| name(&work(&w, &runner, "success")).to_owned());
    assert_eq!(ran, ["test (2)", "test (4)", "test (3)"]);
    let newest = || {
        w.s.db.query_one(
            "SELECT string_agg(concat_ws(' ', position, name, run_attempt), ', ' ORDER BY position)
             FROM ci_jobs WHERE replaced_in IS NULL",
        )
    };
    let all = "0 test (1) 1, 1 test (2) 2, 2 test (4) 2, 3 test (3) 2";
    assert_eq!((newest(), &*jobs(&w, "")[0]), (all.to_owned(), "2 success"));

    // Nothing but what has passed before would be left.
    push(
        &w,
        &git,
        &tmp.path().join("work"),
        &format!("{MATRIX}# Two\n"),
    );
    work(&w, &runner, "success");
    for _ in 0..3 {
        work(&w, &runner, "failure");
    }
    set_numbers(&w, "[1]");
    assert_eq!(again(&w, &w.alice, 2, "failed").status, 200);
    assert_eq!(name(&work(&w, &runner, "success")), "test (1)");
    let run = w.api(&w.alice, "GET", "/runs/2", None).json();
    assert_eq!(
        (&run["state"], &run["attempt"]),
        (&json!("success"), &json!(2))
    );
}

#[test]
fn conf_ci_24_an_attempt_doesnt_overtake_a_newer_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (runner, dir) = (register(&w, &json!({})), tmp.path().join("work"));
    let workflow = "on: push\nconcurrency: {group: deploy, cancel-in-progress: true}\njobs:\n  \
        a: {runs-on: linux, steps: [{run: x}]}\n";
    push(&w, &git, &dir, workflow);
    work(&w, &runner, "failure");
    push(&w, &git, &dir, &format!("{workflow}# again\n"));
    let newer = next(&w.s, &runner);
    let r = again(&w, &w.alice, 1, "all");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(jobs(&w, "")[0], "2 cancelled");
    let error = w.api(&w.alice, "GET", "/runs/1", None).json()["error"].clone();
    assert_eq!(
        error,
        "A newer run of the same concurrency group took its place."
    );
    let state = "SELECT state FROM workflow_runs WHERE number = 2";
    assert_eq!(w.s.db.query_one(state), "running");
    let (_, then) = report(&w.s, &runner, &newer, &end("success"));
    assert_ne!(then, "cancel");
}
