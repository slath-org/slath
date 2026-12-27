// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long CI works for a work order: `conf_agent_13_*`.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::server::{GitClient, PASSWORD, slath_bin};

use crate::ci_reports::{end, report};
use crate::ci_runs::{commit, settled};
use crate::ci_tasks::{next, register};
use crate::fork_merge_requests::eventually;
use crate::work_orders::{World, claimed_with, events, url_with};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const TESTS: &str = "\
on: push
jobs:
  one: {runs-on: linux, steps: [{run: x}]}
  two: {runs-on: linux, steps: [{run: x}]}
";
const WHY: &str = "Work order wo/1 has used its 2 minutes of CI.";

struct Order {
    w: World,
    git: GitClient,
    dir: PathBuf,
    runner: String,
    /// The token that the order's bot works with.
    task: String,
    _tmp: tempfile::TempDir,
}

/// An order with two minutes of CI for a bot whose code runs at once.
fn start() -> Order {
    let w = World::start_with(CONFIG);
    let (_, task, git, tmp) = claimed_with(&w, json!({"max_ci_minutes": 2}));
    let dir = tmp.path().to_owned();
    git.ok(&dir, &["switch", "-q", "main"]);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", TESTS)]);
    git.ok(&dir, &["push", "-q", &url_with(&w, &w.alice), "main"]);
    settled(&w.s);
    // What the person started isn't what this is about.
    w.s.db.execute("DELETE FROM workflow_runs");
    let always = Some(json!({"trust_bot_runs": "always"}));
    let r = w.api(&w.alice, "PATCH", "/ci/settings", always);
    assert_eq!(r.status, 200, "{}", r.body);
    Order {
        runner: register(&w, &json!({})),
        task,
        w,
        git,
        dir,
        _tmp: tmp,
    }
}

impl Order {
    /// The newest run after a push to `branch`.
    fn push(&self, token: &str, branch: &str) -> Value {
        let before = self.git.ok(&self.dir, &["rev-parse", "HEAD"]);
        commit(&self.git, &self.dir, &[("notes.txt", &before)]);
        let (url, to) = (url_with(&self.w, token), format!("HEAD:{branch}"));
        self.git.ok(&self.dir, &["push", "-q", &url, &to]);
        settled(&self.w.s);
        self.newest()
    }

    fn newest(&self) -> Value {
        let runs = self.w.api(&self.w.alice, "GET", "/runs", None).json();
        runs["items"][0].clone()
    }

    fn used(&self) -> Value {
        let order = self.w.api(&self.w.alice, "GET", "/work-orders/1", None);
        order.json()["used_ci_minutes"].clone()
    }

    /// How the jobs of a run ended, and what they say.
    fn jobs(&self, run: &Value) -> String {
        self.w.s.db.query_one(&format!(
            "SELECT string_agg(concat_ws(': ', c.state, c.message), ', ' ORDER BY c.run_attempt, c.key)
             FROM ci_jobs c JOIN workflow_runs r ON r.id = c.run_id WHERE r.number = {}",
            run["number"]
        ))
    }

    /// Takes the next job and reports that it ran for ten minutes.
    fn work(&self) {
        let task = next(&self.w.s, &self.runner);
        assert!(!task.is_null(), "no job");
        self.w.s.db.execute(
            "UPDATE ci_jobs SET started_at = now() - interval '590 seconds'
             WHERE state = 'running'",
        );
        report(&self.w.s, &self.runner, &task, &end("success"));
    }
}

#[test]
fn conf_agent_13_ci_stops_when_the_time_of_an_order_is_used_up() {
    let o = start();
    let s = &o.w.s;
    let run = o.push(&o.task, "wo/1/tests");
    let task = next(s, &o.runner);
    assert_eq!(o.used(), 1, "a started minute counts");
    s.db.execute(
        "UPDATE ci_jobs SET started_at = now() - interval '125 seconds' WHERE state = 'running'",
    );
    assert_eq!(o.used(), 3);

    // The job that waits doesn't start, and the runner hears that it is to
    // stop the other one.
    eventually(s, "the job goes on", || {
        report(s, &o.runner, &task, &json!({"from": 0, "rows": []})).1 == "cancel"
    });
    assert_eq!(next(s, &o.runner), Value::Null);
    report(s, &o.runner, &task, &end("cancelled"));
    settled(s);
    assert_eq!(o.jobs(&run), format!("cancelled: {WHY}, error: {WHY}"));
    assert_eq!(o.newest()["state"], "failure");

    // So does whatever the bot pushes next, and its checks say why.
    let run = o.push(&o.task, "wo/1/again");
    eventually(s, "it still waits", || o.newest()["state"] == "failure");
    assert_eq!(o.jobs(&run), format!("error: {WHY}, error: {WHY}"));
    let commit = run["commit_oid"].as_str().unwrap();
    let path = format!("/commits/{commit}/statuses");
    let statuses = o.w.api(&o.w.alice, "GET", &path, None).json();
    let checks = statuses.as_array().unwrap();
    assert_eq!(checks.len(), 2, "{statuses}");
    for check in checks {
        let says = (&check["state"], &check["description"]);
        assert_eq!(says, (&json!("error"), &json!(WHY)));
    }

    // Whoever gave the order sees it there, once for each run.
    let stopped: Vec<_> = events(&o.w, 1)
        .into_iter()
        .filter(|(action, ..)| action == "ci.run")
        .map(|(_, decision, policy)| format!("{decision} {policy}"))
        .collect();
    assert_eq!(stopped, ["denied order.budget.ci_minutes"; 2]);
    let page = s.login("alice", PASSWORD).get("/alice/demo/work-orders/1");
    assert!(page.body.contains("3 of 2 minutes"), "{}", page.body);
}

#[test]
fn conf_agent_13_only_what_the_bot_starts_for_the_order_counts() {
    let mut o = start();
    let s = &o.w.s;
    // Neither a person nor another bot on a branch of the order.
    for (token, branch) in [(&o.w.bob, "wo/1/by-bob"), (&o.w.agent, "wo/1/by-agent")] {
        o.push(token, branch);
        o.work();
        o.work();
        settled(s);
        assert_eq!(o.newest()["state"], "success", "{branch}");
        assert_eq!(o.used(), 0, "{branch}");
    }

    // Used up, a person can still have the checks.
    let run = o.push(&o.task, "wo/1/tests");
    o.work();
    eventually(s, "it still waits", || o.newest()["state"] == "failure");
    assert_eq!(o.used(), 10);
    let again = format!("/runs/{}/rerun", run["number"]);
    let failed = Some(json!({"jobs": "failed"}));
    let r = o.w.api(&o.w.bob, "POST", &again, failed);
    assert_eq!(r.status, 200, "{}", r.body);
    settled(s);
    o.work();
    settled(s);
    assert_eq!(o.newest()["state"], "success");
    assert_eq!(o.used(), 10);

    // What was used stays used when old runs are removed, first right after
    // the start of the server.
    s.db.execute("UPDATE workflow_runs SET finished_at = now() - interval '10 years'");
    o.w.s.stop();
    o.w.s.start_again(&slath_bin()).unwrap();
    let s = &o.w.s;
    eventually(s, "the runs are still there", || {
        s.db.query_one("SELECT count(*)::text FROM workflow_runs") == "0"
    });
    assert_eq!(o.used(), 10);
}
