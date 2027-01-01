// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A run is trusted on the word of whoever pushed it. If they can't write
//! anymore by the time a runner takes one of its jobs, it doesn't start.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{name, next, register};
use crate::work_orders::{World, url_with};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

/// The second job runs whatever becomes of the first.
const WORKFLOW: &str = "\
on: push
jobs:
  a: {name: a, runs-on: linux, steps: [{run: x, env: {A: \"${{ secrets.KEY }}\"}}]}
  b: {name: b, needs: a, if: always(), runs-on: linux, steps: [{run: x}]}
";

const WHY: &str = "error: Code of whoever pushed this doesn’t run here by itself anymore, so \
    it didn’t start. Run it again to ask for an approval.";

/// Pushes a new commit to `branch` with a token.
fn push(w: &World, git: &GitClient, dir: &Path, token: &str, branch: &str) {
    let workflow = format!("{WORKFLOW}# {branch}\n");
    commit(git, dir, &[(".slath/workflows/ci.yml", &workflow)]);
    let to = format!("HEAD:{branch}");
    git.ok(dir, &["push", "-q", &url_with(w, token), &to]);
    settled(&w.s);
}

/// The jobs of the newest run, with how they ended and why.
fn jobs(w: &World) -> String {
    w.s.db.query_one(
        "SELECT string_agg(concat_ws(': ', key, state, message), E'\\n' ORDER BY key) FROM ci_jobs
         WHERE run_id = (SELECT id FROM workflow_runs ORDER BY number DESC LIMIT 1)",
    )
}

#[test]
fn conf_ci_25_a_job_waits_in_vain_once_its_author_cant_write() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let secret = "/api/v1/repos/alice/demo/ci/secrets/KEY";
    let body = json!({"value": "it's secret"});
    let r = w.s.client().api("PUT", secret, Some(&w.alice), Some(&body));
    assert_eq!(r.status, 204, "{}", r.body);
    let runner = register(&w, &json!({}));
    let finish = |task: &Value| {
        report(&w.s, &runner, task, &end("success"));
        settled(&w.s);
    };

    // As long as bob may write, his jobs run.
    push(&w, &git, &dir, &w.bob, "before");
    let a = next(&w.s, &runner);
    assert_eq!(a["secrets"], json!({"KEY": "it's secret"}));
    finish(&a);
    finish(&next(&w.s, &runner));
    assert_eq!(jobs(&w), "a: success\nb: success");

    let role = |role: &str| {
        let body = Some(json!({"role": role}));
        let r = w.api(&w.alice, "PUT", "/collaborators/bob", body);
        assert!(r.status < 300, "{}", r.body);
    };
    let state = |state: &str| {
        w.s.db.execute(&format!(
            "UPDATE users SET state = '{state}'
             WHERE namespace_id = (SELECT id FROM namespaces WHERE name = 'bob')"
        ));
    };
    let ways: [(&str, &dyn Fn(bool)); 3] = [
        ("role", &|lost| role(if lost { "read" } else { "write" })),
        ("suspended", &|lost| {
            state(if lost { "suspended" } else { "active" })
        }),
        ("deleted", &|lost| {
            state(if lost { "deleted" } else { "active" })
        }),
    ];
    for (way, lose) in ways {
        push(&w, &git, &dir, &w.bob, way);
        lose(true);
        assert_eq!(next(&w.s, &runner), Value::Null, "{way}");
        settled(&w.s);
        // Nor does the one that always runs.
        assert_eq!(next(&w.s, &runner), Value::Null, "{way}");
        settled(&w.s);
        assert_eq!(jobs(&w), format!("a: {WHY}\nb: {WHY}"), "{way}");
        let run = "SELECT state FROM workflow_runs ORDER BY number DESC LIMIT 1";
        assert_eq!(w.s.db.query_one(run), "failure", "{way}");
        // No runner had it, and no token was made for it.
        let taken = "SELECT count(*)::text FROM ci_jobs WHERE state = 'error'
                     AND (attempt > 0 OR task_id IS NOT NULL OR token_hash IS NOT NULL)";
        assert_eq!(w.s.db.query_one(taken), "0", "{way}");
        lose(false);
    }

    // It holds nobody else up, not even in the same request.
    push(&w, &git, &dir, &w.bob, "blocked");
    role("read");
    push(&w, &git, &dir, &w.alice, "main");
    let task = next(&w.s, &runner);
    assert_eq!(name(&task), "a");
    let github = &task["contexts"]["github"];
    assert_eq!(github["ref"], "refs/heads/main", "{github}");
}

#[test]
fn conf_ci_25_a_bot_that_isnt_trusted_anymore_starts_nothing() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let runner = register(&w, &json!({}));
    let trust = |bots: &str| {
        let set = format!("UPDATE repositories SET trust_bot_runs = '{bots}'");
        w.s.db.execute(&set);
    };
    // Bots can't change workflows, so a person adds this one.
    let on = "on: {push: {branches: ['agent*']}}";
    let workflow = WORKFLOW.replace("on: push", on);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", &workflow)]);
    git.ok(&dir, &["push", "-q", &url_with(&w, &w.alice), "HEAD:main"]);
    let push = |branch: &str| {
        commit(&git, &dir, &[("notes.txt", branch)]);
        let to = format!("HEAD:{branch}");
        git.ok(&dir, &["push", "-q", &url_with(&w, &w.agent), &to]);
        settled(&w.s);
    };
    trust("always");
    push("agent");
    trust("never");
    assert_eq!(next(&w.s, &runner), Value::Null);
    settled(&w.s);
    assert!(jobs(&w).starts_with(&format!("a: {WHY}")), "{}", jobs(&w));
    trust("always");
    push("agent-2");
    assert_eq!(name(&next(&w.s, &runner)), "a");
}
