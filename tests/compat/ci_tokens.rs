// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the token of a CI job is good for, and for how long.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_reports::{end, report};
use crate::ci_runners::call;
use crate::ci_runs::{clone, commit, settled};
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

#[test]
fn conf_ci_02_a_job_reports_only_on_its_commit() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "x")]);
    let (_, all, _) = start(&w, &git, &dir);
    let token = all["token"].as_str().unwrap();
    let own = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let before = git.ok(&dir, &["rev-parse", "HEAD~1"]).trim().to_owned();
    let status = |state: &str, context: &str| json!({"state": state, "context": context});
    let send = |commit: &str, body: Value| {
        w.api(token, "POST", &format!("/statuses/{commit}"), Some(body))
    };
    let r = send(&own, status("success", "coverage"));
    assert_eq!(r.status, 201, "{}", r.body);
    let said = (
        &r.json()["reporter"],
        &r.json()["reporter_kind"],
        &r.json()["evidence"],
    );
    assert_eq!(said, (&Value::Null, &json!("ci_job"), &json!("reported")));
    assert_eq!(send(&before, status("success", "coverage")).status, 403);
    // Whatever it says about itself or others, Slath knows better.
    assert_eq!(send(&own, status("success", "ci/ci.yml/none")).status, 201);
    let shown = w.api(&w.alice, "GET", &format!("/commits/{own}/statuses"), None);
    let of = |context: &str| {
        let list = shown.json();
        let found = list
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["context"] == context);
        let found = found.unwrap();
        format!("{} {}", found["state"], found["reporter_kind"]).replace('"', "")
    };
    assert_eq!(of("ci/ci.yml/none"), "pending slath");
    assert_eq!(of("coverage"), "success ci_job");
    // Without the permission, it can't.
    w.s.db
        .execute("UPDATE ci_jobs SET token_scopes = '{repo:read}'");
    assert_eq!(send(&own, status("success", "coverage")).status, 403);
    // Neither can one that runs code nobody has vouched for.
    w.s.db.execute(
        "UPDATE ci_jobs SET token_scopes = '{repo:read,statuses:write}', trust = 'external'",
    );
    assert_eq!(send(&own, status("success", "coverage")).status, 403);
}

#[test]
fn conf_ci_02_a_jobs_report_meets_no_required_check() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (runner, ..) = start(&w, &git, &dir);
    let send = |who: &str, path: &str, body: Value| {
        let r = w.api(who, "POST", path, Some(body));
        assert!(r.status < 300, "{path}: {}", r.body);
        r.json()
    };
    let checks = json!(["security", "ci/ci.yml/all"]);
    let rule =
        json!({"pattern": "main", "required_approvals": 0, "required_status_contexts": checks});
    send(&w.alice, "/protections", rule);
    git.ok(&dir, &["checkout", "-q", "-b", "topic"]);
    commit(&git, &dir, &[("a.txt", "x\n")]);
    git.ok(&dir, &["push", "-q", "origin", "topic"]);
    settled(&w.s);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let job = next(&w.s, &runner);
    assert_eq!(job["job"]["id"], "all");
    let body = json!({"source_branch": "topic", "target_branch": "main", "title": "x"});
    let number = send(&w.alice, "/merge-requests", body)["number"].clone();
    let success = json!({"state": "success", "context": "security"});
    let token = job["token"].as_str().unwrap();
    send(token, &format!("/statuses/{head}"), success);
    report(&w.s, &runner, &job, &end("success"));
    settled(&w.s);
    let path = format!("/merge-requests/{number}/mergeability");
    let r = w.api(&w.alice, "GET", &path, None).json();
    let of_checks = r["requirements"].as_array().unwrap().iter();
    let mut reasons: Vec<_> = of_checks
        .filter(|r| r["key"] == "statuses")
        .map(|r| (r["state"].as_str().unwrap(), r["reason"].as_str().unwrap()))
        .collect();
    let by_job = "security: no status counts; the report by a CI job doesn’t count: the merge \
                  request’s code decides what a job reports; require the job itself instead.";
    let by_slath = "ci/ci.yml/all: success, reported by Slath.";
    reasons.sort_unstable();
    assert_eq!(reasons, [("met", by_slath), ("unmet", by_job)]);
}

#[test]
fn conf_ci_02_a_job_pushes_if_its_workflow_says_so() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (_, all, none) = start(&w, &git, &dir);
    let url = |task: &Value| http_url(&w.s, task["token"].as_str().unwrap(), "alice/demo");
    let (all, none) = (url(&all), url(&none));
    git.fails(&dir, &["push", "-q", &none, "HEAD:refs/heads/x"]);
    commit(&git, &dir, &[("version.txt", "2\n")]);
    for to in ["refs/heads/next", "refs/tags/v2"] {
        git.ok(&dir, &["push", "-q", &all, &format!("HEAD:{to}")]);
    }
    // Otherwise workflows could start each other forever.
    let runs = "SELECT count(*)::text FROM workflow_runs";
    settled(&w.s);
    assert_eq!(w.s.db.query_one(runs), "1");
    let who = "SELECT string_agg(concat_ws(' ', transport, pusher_id, ci_job_id IS NOT NULL), ', ')
               FROM push_events WHERE ci_job_id IS NOT NULL";
    assert_eq!(w.s.db.query_one(who), "http t, http t");
    // Nor is what it pushes trusted: nobody has seen it yet.
    let body = json!({"pattern": "main", "required_approvals": 0});
    let r = w.api(&w.alice, "POST", "/protections", Some(body));
    assert!(r.status < 300, "{}", r.body);
    let refused = |to: &str, why: &str| {
        let said = git.fails(&dir, &["push", "-q", &all, &format!("HEAD:{to}")]);
        assert!(said.contains(why), "{to}: {said}");
    };
    refused(
        "refs/heads/main",
        "CI jobs can’t push to protected branches",
    );
    refused("refs/for/main", "only branches");
    refused("refs/heads/mr/1", "mr/");
    let workflow = JOBS.replace("run: x", "run: y");
    commit(&git, &dir, &[(".slath/workflows/ci.yml", &workflow)]);
    refused("refs/heads/next", "CI jobs can’t change sensitive paths");
    git.ok(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    // Neither does code from a fork write, even if somebody vouched for it,
    // nor code that nobody has vouched for, whatever the workflow says.
    git.ok(&dir, &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
    let body = json!({"source_branch": "topic", "target_branch": "main", "title": "x"});
    let r = w.api(&w.alice, "POST", "/merge-requests", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
    w.s.db.execute(
        "UPDATE workflow_runs SET mr_id = (SELECT id FROM merge_requests), revision = 1
         WHERE number = 1",
    );
    git.ok(&dir, &["push", "-q", &all, "HEAD:refs/heads/w"]);
    w.s.db
        .execute("UPDATE merge_requests SET source_repo_id = NULL");
    git.fails(&dir, &["push", "-q", &all, "HEAD:refs/heads/z"]);
    w.s.db
        .execute("UPDATE workflow_runs SET mr_id = NULL, revision = NULL");
    w.s.db.execute("UPDATE ci_jobs SET trust = 'external'");
    git.fails(&dir, &["push", "-q", &all, "HEAD:refs/heads/y"]);
}
