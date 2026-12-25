// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs of CI runs with a concurrency group of their own. No runner takes
//! them here.

use slath_tests::server::GitClient;

use crate::ci_runs::{CONFIG, clone, commit, go_on, settled};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const DEPLOY: &str = "\
on: push
jobs:
  build: {runs-on: x, steps: [{run: x}]}
  deploy: {concurrency: Production, runs-on: x, steps: [{run: x}]}
  docs: {concurrency: {group: docs, cancel-in-progress: true}, runs-on: x, steps: [{run: x}]}
";

const PARTS: &str = "\
on: push
jobs:
  part:
    concurrency: parts
    runs-on: x
    strategy: {matrix: {n: [1, 2, 3]}}
    steps: [{run: x}]
";

/// The states of all jobs with this ID, by run and place in the matrix.
fn states(w: &World, key: &str) -> String {
    settled(&w.s);
    w.s.db.query_one(&format!(
        "SELECT string_agg(c.state || CASE WHEN c.cancel_requested_at IS NULL THEN '' ELSE '!' END,
             ' ' ORDER BY r.number, c.position)
         FROM ci_jobs c JOIN workflow_runs r ON r.id = c.run_id WHERE c.key = '{key}'"
    ))
}

/// Changes a run's job as its runner would.
fn set(w: &World, run: u32, key: &str, state: &str) {
    let finished = if state == "running" { "NULL" } else { "now()" };
    w.s.db.execute(&format!(
        "UPDATE ci_jobs SET state = '{state}', finished_at = {finished}
         WHERE key = '{key}' AND finished_at IS NULL
           AND run_id = (SELECT id FROM workflow_runs WHERE number = {run})"
    ));
    go_on(&w.s, run);
}

#[test]
fn conf_ci_01_jobs_of_a_group_never_overlap() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/deploy.yml", DEPLOY)]);
    let push = || {
        git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", "again"]);
        git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
        settled(&w.s);
    };
    push();
    assert_eq!(states(&w, "deploy"), "queued");
    set(&w, 1, "deploy", "running");
    // One waits: the newest. The other jobs of the runs don't.
    push();
    assert_eq!(states(&w, "deploy"), "running waiting");
    let run = w.api(&w.carol, "GET", "/runs/2", None).json();
    let of_run: Vec<_> = run["jobs"].as_array().unwrap().iter().collect();
    let shown: Vec<_> = of_run
        .iter()
        .map(|j| j["state"].as_str().unwrap())
        .collect();
    assert_eq!(shown, ["queued", "waiting", "queued"]);
    push();
    assert_eq!(states(&w, "deploy"), "running cancelled! waiting");
    assert_eq!(states(&w, "build"), "queued queued queued");
    // With `cancel-in-progress`, no job of an older run is left.
    assert_eq!(states(&w, "docs"), "cancelled! cancelled! queued");
    set(&w, 1, "deploy", "success");
    assert_eq!(states(&w, "deploy"), "success cancelled! queued");

    // One that a runner has is asked to stop, and keeps its place until it
    // has.
    set(&w, 3, "docs", "running");
    push();
    let before = "cancelled! cancelled!";
    assert_eq!(states(&w, "docs"), format!("{before} running! waiting"));
    set(&w, 3, "docs", "cancelled");
    assert_eq!(states(&w, "docs"), format!("{before} cancelled! queued"));

    // Cancelling a run makes room, too.
    assert_eq!(states(&w, "deploy"), "success cancelled! queued waiting");
    let r = w.api(&w.bob, "POST", "/runs/3/cancel", None);
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(states(&w, "deploy"), "success cancelled! cancelled queued");
    let r = w.api(&w.bob, "POST", "/runs/4/cancel", None);
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(
        states(&w, "deploy"),
        "success cancelled! cancelled cancelled"
    );
}

#[test]
fn conf_ci_01_a_matrix_can_share_a_group() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/parts.yml", PARTS)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    // As on GitHub, a group has room for one that runs and one that waits.
    assert_eq!(states(&w, "part"), "queued cancelled! waiting");
}

#[test]
fn conf_ci_08_external_runs_have_groups_of_their_own() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let whole = format!("concurrency: {{group: all, cancel-in-progress: true}}\n{PARTS}");
    let files = [
        (".slath/workflows/deploy.yml", DEPLOY),
        (".slath/workflows/whole.yml", whole.as_str()),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", "again"]);
    let of_agent = http_url(&w.s, &w.agent, "alice/demo");
    git.ok(&dir, &["push", "-q", &of_agent, "HEAD:topic"]);
    settled(&w.s);
    // As if someone had approved them.
    w.s.db.execute(
        "UPDATE workflow_runs SET state = 'waiting',
             concurrency_group = CASE WHEN workflow_path LIKE '%whole.yml' THEN 'all' END
         WHERE trust = 'external'",
    );
    let external =
        "SELECT string_agg(number::text, ' ') FROM workflow_runs WHERE trust = 'external'";
    for run in w.s.db.query_one(external).split(' ') {
        go_on(&w.s, run.parse().unwrap());
    }
    assert_eq!(states(&w, "docs"), "queued queued");
    let runs = w.s.db.query_one(
        "SELECT string_agg(trust || ' ' || state, ', ' ORDER BY number) FROM workflow_runs
         WHERE workflow_path LIKE '%whole.yml'",
    );
    assert_eq!(runs, "trusted running, external running");
}
