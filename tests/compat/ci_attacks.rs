// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attacks on CI that have worked on other forges.

use serde_json::{Value, json};
use slath_tests::http::form_encode;
use slath_tests::server::GitClient;

use crate::ci_artifacts::hash;
use crate::ci_mr_runs::{open_from_fork, update};
use crate::ci_runners::{call, registration, runner};
use crate::ci_runs::{commit, settled};
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const CHECK: &str = "\
name: Check
on: {pull_request: {types: [opened, synchronize, reopened, ready_for_review, closed]}}
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

/// Gitea let the runs of a stranger start as soon as a maintainer did
/// something to the merge request (GHSA-xh39-mxw9-34pp, GHSA-7w2r-xwp6-mh6c).
#[test]
fn conf_ci_03_whatever_a_maintainer_clicks_only_an_approval_starts_outside_code() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    open_from_fork(&w, &git, &tmp.path().join("work"), CHECK);
    let review = json!({"verdict": "approve", "body": "Fine, let it run."});
    let r = w.api(&w.bob, "POST", "/merge-requests/2/reviews", Some(review));
    assert_eq!(r.status, 201, "{}", r.body);
    for change in [
        json!({"title": "Better title"}),
        json!({"description": "Better description"}),
        json!({"draft": true}),
        json!({"draft": false}),
        json!({"state": "closed"}),
        json!({"state": "open"}),
    ] {
        update(&w, &w.bob, change);
        settled(&w.s);
    }
    let runs = w.s.db.query_one(
        "SELECT count(*) || ' ' || string_agg(DISTINCT concat_ws(' ', trust, state, approved_at), ',')
         FROM workflow_runs",
    );
    // Opened, ready, closed, and opened again.
    assert_eq!(runs, "4 external awaiting_approval");
    assert_eq!(w.s.db.query_one("SELECT count(*)::text FROM ci_jobs"), "0");
}

/// The runner of Gitea passed `options` on to Docker, which gave a job the
/// whole machine (GHSA-x4q3-gcj3-m6cf).
#[test]
fn conf_ci_04_a_workflow_cannot_ask_for_the_machine() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let dir = tmp.path().join("work");
    push(
        &w,
        &git,
        &dir,
        "on: workflow_dispatch\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n",
    );
    let mut asks: Vec<String> = [
        "--privileged",
        "-v /var/run/docker.sock:/var/run/docker.sock",
        "--volume=/:/host",
        "--mount type=bind,src=/,dst=/host",
        "--pid=host",
        "--network host",
        "--cap-add SYS_ADMIN",
        "--security-opt seccomp=unconfined",
        "--device /dev/kmsg",
        "--userns=host",
        "--health-cmd x --privileged",
        "--health-cmd 'x' '--privileged'",
        "--entrypoint /slath/slath-runner",
        "$(id)",
    ]
    .iter()
    .flat_map(|options| {
        let options = json!(options);
        [
            format!("container: {{image: x, options: {options}}}"),
            format!("services: {{s: {{image: x, options: {options}}}}}"),
        ]
    })
    .collect();
    asks.extend(
        [
            "container: --privileged",
            "container: {image: '--privileged x'}",
            "container: {image: /etc}",
            "container: {image: x, volumes: ['/var/run/docker.sock:/s']}",
            "container: {image: x, volumes: ['/:/host']}",
            "container: {image: x, privileged: true}",
            "services: {s: {image: x, volumes: ['/etc:/host']}}",
            "services: {'--privileged': {image: x}}",
        ]
        .map(str::to_owned),
    );
    let files: Vec<(String, String)> = (0..)
        .zip(&asks)
        .map(|(n, ask)| {
            let text = format!(
                "on: push\njobs:\n  a:\n    runs-on: linux\n    {ask}\n    steps: [{{run: id}}]\n"
            );
            (format!(".slath/workflows/ask-{n:02}.yml"), text)
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    let accepted = w.s.db.query_one(
        "SELECT coalesce(string_agg(workflow_path || ' ' || state, ', '), '') FROM workflow_runs
         WHERE state <> 'error'",
    );
    assert_eq!(accepted, "", "{asks:#?}");
    let all = w.s.db.query_one("SELECT count(*)::text FROM workflow_runs");
    assert_eq!(all, asks.len().to_string());
    assert_eq!(next(&w.s, &runner), Value::Null);
}

/// In Gitea, a signed address for a file of one repository could be read as
/// one of another (GHSA-fj8v-hjwv-qm88). Here a runner names its own job,
/// and people name the repository.
#[test]
fn conf_ci_03_files_of_a_run_stay_in_their_repository() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let one = "on: push\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";
    let of_alice = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), one);
    let task_of_alice = next(&w.s, &of_alice);

    // Dave has a repository with a runner and a run of his own.
    let dave = crate::fork_merge_requests::token(&w.s, "dave");
    let body = json!({"namespace": "dave", "name": "own", "visibility": "private"});
    let r =
        w.s.client()
            .api("POST", "/api/v1/repos", Some(&dave), Some(&body));
    assert_eq!(r.status, 201, "{}", r.body);
    let path = "/api/v1/repos/dave/own/ci/runners/registration-token";
    let request = runner(&registration(&w.s, &dave, path));
    let r = call(&w.s, "/api/runner/v1/register", None, &request);
    let of_dave = r.json()["credential"].as_str().unwrap().to_owned();
    let own = tmp.path().join("own");
    std::fs::create_dir(&own).unwrap();
    git.ok(&own, &["init", "-qb", "main"]);
    commit(&git, &own, &[(".slath/workflows/ci.yml", one)]);
    let url = http_url(&w.s, &dave, "dave/own");
    git.ok(&own, &["push", "-q", &url, "HEAD:main"]);
    settled(&w.s);
    let task_of_dave = next(&w.s, &of_dave);
    assert_ne!(task_of_dave, Value::Null);

    let at = |runner: &str, method: &str, task: &Value, rest: &str, body: Option<&[u8]>| {
        let path = format!(
            "/api/runner/v1/tasks/{}/{rest}",
            task["id"].as_str().unwrap()
        );
        let credential = format!("Bearer {runner}");
        let headers = [
            ("slath-runner-protocol", "1"),
            ("authorization", &*credential),
        ];
        let body = body.map(|body| ("application/octet-stream", body.to_vec()));
        w.s.client().request(method, &path, &headers, body)
    };
    let secret = b"what alice has built";
    let query = form_encode(&[("name", "build"), ("sha256", &hash(secret))]);
    let kept = at(
        &of_alice,
        "POST",
        &task_of_alice,
        &format!("artifacts?{query}"),
        Some(secret),
    );
    assert_eq!(kept.status, 200, "{}", kept.body);
    let id = kept.json()["id"].as_str().unwrap().to_owned();
    let file = format!("artifacts/{id}");
    assert_eq!(
        at(&of_alice, "GET", &task_of_alice, &file, None).bytes,
        secret
    );

    // With the ID of the file, of the job, or of both.
    for (task, rest) in [
        (&task_of_dave, &*file),
        (&task_of_alice, &*file),
        (&task_of_alice, "artifacts"),
    ] {
        let r = at(&of_dave, "GET", task, rest, None);
        assert_eq!(r.status, 404, "{rest}: {}", r.body);
    }
    let own = at(&of_dave, "GET", &task_of_dave, "artifacts", None);
    assert_eq!(own.json()["artifacts"], json!([]));
    // And with all kinds of addresses.
    for path in [
        "dave/own/runs/1/artifacts/build",
        "dave/own/runs/1/artifacts/..%2F..%2F..%2F..%2Falice%2Fdemo%2Fruns%2F1%2Fartifacts%2Fbuild",
        "dave/own%2F..%2F..%2Falice%2Fdemo/runs/1/artifacts/build",
        "alice/demo/runs/1/artifacts/build",
        "alice/demo/runs/1/jobs/a/log.txt",
        "alice/demo/runs/1",
    ] {
        let path = format!("/api/v1/repos/{path}");
        let r = w.s.client().api("GET", &path, Some(&dave), None);
        assert_eq!(r.status, 404, "{path}: {}", r.body);
        assert!(!r.body.contains("alice has"), "{path}");
    }
}
