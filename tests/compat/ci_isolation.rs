// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Code of bots that runs without a person's approval, where nothing can be
//! lost: without secrets, and on runners that are there for one job.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{name, next, register};
use crate::work_orders::{World, url_with};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

/// `deploy` reads secrets, but only on the default branch.
const TESTS: &str = "\
on: push
permissions: {contents: write, statuses: write}
jobs:
  test: {name: test, runs-on: linux, steps: [{run: x, env: {T: \"${{ secrets.GITHUB_TOKEN }}\"}}]}
  deploy:
    needs: test
    if: github.ref == 'refs/heads/main'
    runs-on: linux
    steps: [{run: x, env: {A: \"${{ secrets.KEY }}\"}}]
";

struct Bots {
    w: World,
    git: GitClient,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

/// Bots can't change workflows, so a person adds it.
fn start(workflow: &str) -> Bots {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", workflow)]);
    let main = url_with(&w, &w.alice);
    git.ok(&dir, &["push", "-q", &main, "HEAD:main"]);
    settled(&w.s);
    // What the person started isn't what this is about.
    w.s.db.execute("DELETE FROM workflow_runs");
    let bots = Bots {
        w,
        git,
        dir,
        _tmp: tmp,
    };
    bots.let_run("isolated");
    bots
}

impl Bots {
    fn let_run(&self, how: &str) {
        let body = Some(json!({"trust_bot_runs": how}));
        let r = self.w.api(&self.w.alice, "PATCH", "/ci/settings", body);
        assert_eq!((r.status, &r.json()["trust_bot_runs"]), (200, &json!(how)));
    }

    /// The newest run after a push to `branch`.
    fn push(&self, token: &str, branch: &str) -> Value {
        let before = self.git.ok(&self.dir, &["rev-parse", "HEAD"]);
        commit(&self.git, &self.dir, &[("notes.txt", &before)]);
        let to = format!("HEAD:{branch}");
        let url = url_with(&self.w, token);
        self.git.ok(&self.dir, &["push", "-q", &url, &to]);
        settled(&self.w.s);
        self.newest()
    }

    fn newest(&self) -> Value {
        let runs = self.w.api(&self.w.alice, "GET", "/runs", None).json();
        runs["items"][0].clone()
    }

    fn runner(&self, name: &str, with: &Value, accepts_external: bool) -> String {
        let mut with = with.clone();
        with["name"] = json!(name);
        let credential = register(&self.w, &with);
        self.w.s.db.execute(&format!(
            "UPDATE runners SET accepts_external = {accepts_external} WHERE name = '{name}'"
        ));
        credential
    }
}

#[test]
fn conf_ci_12_bots_code_runs_only_on_runners_for_one_job() {
    let b = start(TESTS);
    let s = &b.w.s;
    for (name, body) in [("KEY", "it's secret"), ("OTHER", "it's secret, too")] {
        let path = format!("/ci/secrets/{name}");
        let r =
            b.w.api(&b.w.alice, "PUT", &path, Some(json!({"value": body})));
        assert_eq!(r.status, 204, "{}", r.body);
    }
    let run = b.push(&b.w.agent, "agent");
    assert_eq!(run["state"], "running", "{run}");
    assert_eq!(
        (&run["trust"], &run["is_isolated"]),
        (&json!("external"), &json!(true))
    );
    assert_eq!(
        (&run["approved_at"], &run["withheld_secrets"]),
        (&Value::Null, &json!([]))
    );

    // One for many jobs doesn't get it, even if it takes code from outside,
    // nor does one that refuses that, as all without containers do.
    let one = || json!({"ephemeral": true});
    for (name, with, accepts) in [
        ("shared", json!({}), true),
        ("closed", one(), false),
        ("host", json!({"ephemeral": true, "mode": "host"}), false),
    ] {
        let runner = b.runner(name, &with, accepts);
        assert_eq!(next(s, &runner), Value::Null, "{name}");
    }
    let page = "/alice/demo/settings/ci";
    let mut alice = s.login("alice", PASSWORD);
    assert!(alice.get(page).body.contains("needs a runner for one job"));

    let runner = b.runner("one", &one(), true);
    let task = next(s, &runner);
    assert_eq!(name(&task), "test");
    assert_eq!(
        (&task["trust"], &task["secrets"]),
        (&json!("external"), &json!({}))
    );
    // Its token only reads, whatever the workflow asks for.
    let token = task["token"].as_str().unwrap();
    let try_it = |method: &str, path: &str, body: Option<Value>| {
        let path = format!("/api/v1/repos/alice/demo{path}");
        s.client()
            .api(method, &path, Some(token), body.as_ref())
            .status
    };
    assert_eq!(try_it("GET", "/runs", None), 200);
    let status = json!({"context": "x", "state": "success"});
    let commit = run["commit_oid"].as_str().unwrap();
    assert_eq!(
        try_it("POST", &format!("/statuses/{commit}"), Some(status)),
        403
    );
    report(s, &runner, &task, &end("success"));
    settled(s);
    assert_eq!(b.newest()["state"], "success");
}

#[test]
fn conf_ci_12_a_run_that_reads_a_secret_waits_for_a_person() {
    let b = start(&TESTS.replace("refs/heads/main", "refs/heads/agent"));
    let one = json!({"ephemeral": true});
    let runner = b.runner("one", &one, true);
    // It could start the job that reads it.
    let run = b.push(&b.w.agent, "agent");
    assert_eq!(run["state"], "awaiting_approval", "{run}");
    assert_eq!(
        (&run["withheld_secrets"], &run["is_isolated"]),
        (&json!(["KEY"]), &json!(false))
    );
    assert_eq!(next(&b.w.s, &runner), Value::Null);
    let mut alice = b.w.s.login("alice", PASSWORD);
    let page = format!("/alice/demo/runs/{}", run["number"]);
    assert!(alice.get(&page).body.contains("it reads <code>KEY</code>"));

    // The approval is for one commit, by a person, and gives no secrets.
    let approve = format!("/runs/{}/approve", run["number"]);
    assert_eq!(b.w.api(&b.w.agent, "POST", &approve, None).status, 403);
    assert_eq!(b.w.api(&b.w.alice, "POST", &approve, None).status, 200);
    settled(&b.w.s);
    let shared = b.runner("shared", &json!({}), true);
    let task = next(&b.w.s, &shared);
    assert_eq!((name(&task), &task["secrets"]), ("test", &json!({})));
    assert_eq!(b.push(&b.w.agent, "agent")["state"], "awaiting_approval");
    // On another branch, that job can't start.
    assert_eq!(b.push(&b.w.agent, "other")["is_isolated"], true);
}

#[test]
fn conf_ci_12_the_setting_counts_until_a_runner_has_the_job() {
    let b = start(TESTS);
    let one = json!({"ephemeral": true});
    let runner = b.runner("one", &one, true);
    // People who may write are trusted as always, and others aren't.
    assert_eq!(b.push(&b.w.bob, "bob")["trust"], "trusted");
    b.w.s.db.execute("DELETE FROM workflow_runs");

    b.push(&b.w.agent, "agent");
    b.let_run("never");
    assert_eq!(next(&b.w.s, &runner), Value::Null);
    settled(&b.w.s);
    let run = b.newest();
    assert_eq!(run["state"], "failure", "{run}");
    // Again, it asks for an approval; allowed again, it doesn't.
    let rerun = format!("/runs/{}/rerun", run["number"]);
    let again = || {
        let r =
            b.w.api(&b.w.alice, "POST", &rerun, Some(json!({"jobs": "all"})));
        assert_eq!(r.status, 200, "{}", r.body);
        settled(&b.w.s);
        b.newest()
    };
    assert_eq!(again()["state"], "awaiting_approval");
    let r = b.w.api(
        &b.w.alice,
        "POST",
        &format!("/runs/{}/cancel", run["number"]),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    settled(&b.w.s);
    b.let_run("isolated");
    let run = b.push(&b.w.agent, "next");
    assert_eq!(
        (&run["state"], &run["is_isolated"]),
        (&json!("running"), &json!(true))
    );

    // A person can let it use other runners, for this commit.
    let shared = b.runner("shared", &json!({}), true);
    assert_eq!(next(&b.w.s, &shared), Value::Null);
    let approve = format!("/runs/{}/approve", run["number"]);
    assert_eq!(b.w.api(&b.w.agent, "POST", &approve, None).status, 403);
    let r = b.w.api(&b.w.bob, "POST", &approve, None);
    assert_eq!((r.status, &r.json()["is_isolated"]), (200, &json!(false)));
    let task = next(&b.w.s, &shared);
    assert_eq!((name(&task), &task["trust"]), ("test", &json!("external")));
}
