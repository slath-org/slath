// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the token of a CI job is good for, and for how long.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_reports::{end, report};
use crate::ci_runners::call;
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const JOBS: &str = "\
on: push
permissions: write-all
jobs:
  all: {runs-on: linux, steps: [{run: x}]}
  none: {runs-on: linux, permissions: {statuses: write}, steps: [{run: x}]}
";

/// The jobs `all` and `none`, both running, and their runner.
fn start(w: &World, git: &GitClient, dir: &std::path::Path) -> (String, Value, Value) {
    let runner = register(w, &json!({}));
    push(w, git, dir, JOBS);
    let (all, none) = (next(&w.s, &runner), next(&w.s, &runner));
    assert_eq!(
        (&all["job"]["id"], &none["job"]["id"]),
        (&json!("all"), &json!("none"))
    );
    (runner, all, none)
}

/// The status of reading alice/demo with a token, through the API and Git.
fn reads(w: &World, git: &GitClient, token: &str) -> (u16, bool) {
    let api = w.api(token, "GET", "/commits", None).status;
    let url = http_url(&w.s, token, "alice/demo");
    let mut fetch = git.cmd(w.s.data_dir().as_path());
    let fetch = fetch.args(["ls-remote", &url, "refs/heads/main"]).output();
    (api, fetch.unwrap().status.success())
}

#[test]
fn conf_sec_02_a_job_reads_only_its_repository() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (_, all, none) = start(&w, &git, &dir);
    let token = |task: &Value| task["token"].as_str().unwrap().to_owned();
    let (all, none) = (token(&all), token(&none));
    assert_eq!(reads(&w, &git, &all), (200, true));
    // Its `permissions` don't name `contents`.
    assert_eq!(reads(&w, &git, &none), (403, false));

    // Another repository of the same owner doesn't exist for it.
    let other = json!({"namespace": "alice", "name": "other", "visibility": "private"});
    let mut c = w.s.client();
    let r = c.api("POST", "/api/v1/repos", Some(&w.alice), Some(&other));
    assert_eq!(r.status, 201, "{}", r.body);
    let r = c.api("GET", "/api/v1/repos/alice/other", Some(&all), None);
    assert_eq!(r.status, 404, "{}", r.body);
    // Neither is it alice, who has pushed the code, nor anybody else.
    for (method, path, body) in [
        ("GET", "/api/v1/user", None),
        ("GET", "/api/v1/user/tokens", None),
        (
            "PATCH",
            "/api/v1/repos/alice/demo",
            Some(json!({"description": "x"})),
        ),
        (
            "POST",
            "/api/v1/repos/alice/demo/issues",
            Some(json!({"title": "x"})),
        ),
        (
            "POST",
            "/api/v1/repos/alice/demo/runs",
            Some(json!({"workflow": "ci.yml"})),
        ),
        (
            "POST",
            "/api/v1/repos/alice/demo/ci/runners/registration-token",
            None,
        ),
    ] {
        let r = c.api(method, path, Some(&all), body.as_ref());
        assert!(
            matches!(r.status, 401 | 403),
            "{path}: {} {}",
            r.status,
            r.body
        );
    }
    let url = http_url(&w.s, &all, "alice/demo");
    git.fails(&dir, &["push", "-q", &url, "HEAD:refs/heads/from-ci"]);
    let r = call(
        &w.s,
        "/api/runner/v1/tasks/next",
        Some(&all),
        &json!({"version": "1", "free": 1}),
    );
    assert_eq!(r.status, 401, "{}", r.body);
}

#[test]
fn conf_sec_02_the_token_of_a_job_ends_with_it() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (runner, all, none) = start(&w, &git, &tmp.path().join("work"));
    let token = all["token"].as_str().unwrap();
    assert_eq!(reads(&w, &git, token), (200, true));
    // An external job only reads, even if its workflow asks for more.
    w.s.db.execute("UPDATE ci_jobs SET trust = 'external'");
    assert_eq!(reads(&w, &git, token), (200, true));
    // Also if nobody says that the job is over.
    w.s.db
        .execute("UPDATE ci_jobs SET started_at = now() - interval '371 minutes'");
    assert_eq!(reads(&w, &git, token), (401, false));
    w.s.db.execute("UPDATE ci_jobs SET started_at = now()");
    assert_eq!(reads(&w, &git, token), (200, true));
    report(&w.s, &runner, &all, &end("success"));
    assert_eq!(reads(&w, &git, token), (401, false));
    report(&w.s, &runner, &none, &end("success"));
}
