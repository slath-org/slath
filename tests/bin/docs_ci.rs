// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI for the documentation's screenshots: acme's two runners, and the runs
//! of acme/payments on a day like any other, the last of which failed.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::ci_runner::{CiRunner, step};
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::{GitClient, TestServer};

const WORKFLOW: &str = "\
name: Checks
on: [push, pull_request]
jobs:
  build:
    runs-on: linux
    steps:
      - uses: actions/checkout@v6
      - {name: Build, run: cargo build --locked}
  docs:
    runs-on: linux
    steps:
      - {name: Check links, run: ./links.sh}
  test:
    needs: build
    runs-on: linux
    strategy: {matrix: {toolchain: [stable, beta]}}
    steps:
      - uses: actions/checkout@v6
      - {name: Run the tests, run: cargo test --locked}
  publish:
    needs: [test, docs]
    runs-on: linux
    steps: [{name: Publish, run: cargo publish}]
";

pub fn seed(server: &TestServer, password: &str) {
    let mut ada = server.login("ada", password);
    create_repo(&mut ada, "acme", "payments", "private");
    let token = create_token(&mut ada, "ci", &["repo:write", "user:write"]);
    let register = |name| CiRunner::register(server, &token, "orgs/acme", name);
    let runners = ["build-1", "build-2"].map(register);
    for (runner, jobs) in runners.iter().zip([4, 2]) {
        runner.tell(
            &about(jobs),
            &json!([
                {"code": "engine.works", "status": "ok"},
                {"code": "git.works", "status": "ok"},
                {"code": "disk.low", "status": "ok"},
            ]),
        );
    }
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = format!("http://git:{token}@{}/acme/payments.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(w.join(".slath/workflows")).unwrap();
    std::fs::write(w.join(".slath/workflows/checks.yml"), WORKFLOW).unwrap();

    push(&git, w, &url, "Refund a payment");
    run(&runners[0], true);
    ended(server, 1, "success");
    server.db.execute(&times(1, "22 hours"));
    server.db.execute(BETWEEN);
    push(&git, w, &url, "Round amounts to the currency's unit");
    run(&runners[0], false);
    ended(server, 13, "failure");
    server.db.execute(&times(13, "12 minutes"));
}

fn ended(server: &TestServer, number: u32, state: &str) {
    let query = format!("SELECT state FROM workflow_runs WHERE number = {number}");
    let start = std::time::Instant::now();
    while server.db.query_one(&query) != state {
        assert!(start.elapsed().as_secs() < 30, "run {number} doesn't end");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// As if a run had begun so long ago and its jobs had taken some time, in
/// seconds from its start.
fn times(number: u32, ago: &str) -> String {
    format!(
        "UPDATE workflow_runs SET created_at = now() - interval '{ago}',
             started_at = now() - interval '{ago}',
             finished_at = now() - interval '{ago}' + interval '218 seconds'
             WHERE number = {number};
         UPDATE ci_jobs j SET
             queued_at = r.started_at + t.queued * interval '1 second',
             started_at = r.started_at + (t.started + j.position * 9) * interval '1 second',
             finished_at = r.started_at + (t.ended + j.position * 12) * interval '1 second'
             FROM workflow_runs r, (VALUES ('build', 0, 4, 86), ('docs', 0, 4, 25),
                 ('test', 86, 91, 188), ('publish', 200, 202, 218)) t (key, queued, started, ended)
             WHERE r.number = {number} AND r.id = j.run_id AND t.key = j.key"
    )
}

/// Eleven more that went like the first one, some of which overlap, and
/// whose jobs waited longer around noon.
const BETWEEN: &str = "
INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
    workflow_blob_oid, commit_oid, ref, event, actor_id, trust, contexts, state,
    created_at, started_at, finished_at)
SELECT gen_random_uuid(), repo_id, n, trigger_key || n, workflow_path, workflow_name,
    workflow_blob_oid, commit_oid, ref, event, actor_id, trust, contexts, state,
    created_at + later, started_at + later, finished_at + later
FROM workflow_runs, (VALUES (2, interval '40 minutes'), (3, interval '3 hours'),
    (4, interval '3 hours 2 minutes'), (5, interval '7 hours'), (6, interval '9 hours'),
    (7, interval '9 hours 1 minute'), (8, interval '9 hours 3 minutes'), (9, interval '13 hours'),
    (10, interval '16 hours'), (11, interval '19 hours'), (12, interval '19 hours 2 minutes'))
    v (n, later);
INSERT INTO workflow_jobs (run_id, key, position, needs, outcome)
SELECT r.id, key, position, needs, outcome
FROM workflow_jobs, workflow_runs r WHERE r.number > 1;
INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels, payload,
    matrix, strategy, continue_on_error, timeout_minutes, state, queued_at, started_at,
    finished_at, runner_id, step_names)
SELECT gen_random_uuid(), r.id, j.key, j.repo_id, j.trust, j.position, j.name, j.context, labels,
    payload, matrix, strategy, continue_on_error, timeout_minutes, j.state,
    j.queued_at + (r.started_at - first.started_at)
        - CASE WHEN r.number BETWEEN 6 AND 8 THEN r.number * interval '5 seconds'
               ELSE interval '0' END,
    j.started_at + (r.started_at - first.started_at),
    j.finished_at + (r.started_at - first.started_at),
    CASE WHEN r.number % 3 = 0 THEN (SELECT id FROM runners WHERE name = 'build-2')
         ELSE j.runner_id END, j.step_names
FROM ci_jobs j JOIN workflow_runs first ON first.id = j.run_id, workflow_runs r
WHERE r.number > 1;
UPDATE repositories SET next_run_number = 13 WHERE next_run_number = 2;
";

fn about(jobs: u32) -> Value {
    json!({"version": "0.5.0", "jobs": jobs, "containers": {
        "engine": "Podman", "version": "6.2.0", "is_rootless": true, "image": "debian:13",
        "memory_bytes": 4_294_967_296_u64, "cpu_millis": 2000, "processes": 4096,
        "disk_bytes": 21_474_836_480_u64, "may_change_users": true, "may_build_images": false,
    }})
}

fn push(git: &GitClient, w: &Path, url: &str, about: &str) {
    std::fs::write(w.join("README.md"), about).unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", about]);
    git.ok(w, &["push", "-q", url, "main"]);
}

/// All jobs of a run, the last test of which can fail.
fn run(runner: &CiRunner, is_good: bool) {
    let built = json!([
        step(0, 0, 4_000, "success"),
        step(1, 4_000, 78_000, "success")
    ]);
    let build = [
        (0, "Fetched 1 commit of acme/payments"),
        (1, "   \u{1b}[1;32mCompiling\u{1b}[0m payments v2.3.0"),
        (1, "    \u{1b}[1;32mFinished\u{1b}[0m in 1m 18s"),
    ];
    runner.work("build", (&build, &[]), &built, Some(true));
    let docs = json!([step(0, 0, 21_000, "success")]);
    runner.work(
        "docs",
        (&[(0, "14 links are fine")], &[]),
        &docs,
        Some(true),
    );
    let good = [
        (0, "Fetched 1 commit of acme/payments"),
        (1, "running 4 tests"),
        (1, "test refunds::in_full ... \u{1b}[32mok\u{1b}[0m"),
        (1, "test refunds::in_part ... \u{1b}[32mok\u{1b}[0m"),
        (1, "test amounts::rounds_to_cents ... \u{1b}[32mok\u{1b}[0m"),
        (1, "test amounts::rounds_to_yen ... \u{1b}[32mok\u{1b}[0m"),
    ];
    let bad = [
        good[0],
        good[1],
        good[2],
        good[3],
        good[4],
        (
            1,
            "test amounts::rounds_to_yen ... \u{1b}[31mFAILED\u{1b}[0m",
        ),
        (1, "##[error]src/amounts.rs:48: expected 1200, found 1200.5"),
        (1, "##[error]The program ended with the code 101."),
    ];
    let tested = |outcome| {
        json!([
            step(0, 0, 3_000, "success"),
            step(1, 3_000, 94_000, outcome)
        ])
    };
    let ok = tested("success");
    runner.work("test (stable)", (&good, &[]), &ok, Some(true));
    if is_good {
        runner.work("test (beta)", (&good, &[]), &ok, Some(true));
        let published = json!([step(0, 0, 16_000, "success")]);
        let lines = [(0, "Published payments v2.3.0")];
        runner.work("publish", (&lines, &[]), &published, Some(true));
    } else {
        runner.work("test (beta)", (&bad, &[]), &tested("failure"), Some(false));
    }
}
