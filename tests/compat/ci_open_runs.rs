// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The list of what runs right now in a repository.

use serde_json::json;
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_pages::part;
use crate::ci_reports::{end, report};
use crate::ci_runs::settled;
use crate::ci_tasks::{name, next, push, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const WORKFLOW: &str = "\
name: Checks
on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    needs: build
    strategy: {fail-fast: false, matrix: {v: [1, 2]}}
    runs-on: linux
    steps: [{run: make test}]
  nightly: {if: github.event_name == 'schedule', runs-on: linux, steps: [{run: x}]}
";
const RUNS: &str = "/alice/demo/runs";

/// The rows of a page: those that go on, and those that have ended.
fn rows(page: &str) -> (Vec<&str>, Vec<&str>) {
    let of = |start: &str| {
        let rows = page.split(start).skip(1);
        rows.filter_map(|row| row.split_once("id=\"run-")?.1.split('"').next())
            .collect()
    };
    (of("<li class=\"run-row "), of("<li class=\"item-row\""))
}

/// How far the jobs of each run are, in words.
fn jobs(page: &str) -> Vec<&str> {
    let words = page.split(">Jobs: ").skip(1);
    words.filter_map(|jobs| jobs.split('<').next()).collect()
}

#[test]
fn conf_ci_23_a_repository_starts_with_what_runs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let mut carol = w.s.login("carol", PASSWORD);
    let runner = register(&w, &json!({}));
    push(&w, &git, &dir, WORKFLOW);
    let mut page = || part(&mut carol, RUNS).body;

    // What's skipped isn't part of it, and `test` has no combinations yet.
    let build = next(&w.s, &runner);
    let list = page();
    assert_eq!(rows(&list), (vec!["1"], vec![]));
    assert_eq!(jobs(&list), ["1 running, 1 waiting"]);
    assert!(list.contains("Running now") && !list.contains("Finished"));
    report(&w.s, &runner, &build, &end("success"));
    settled(&w.s);
    assert_eq!(jobs(&page()), ["1 passed, 2 waiting"]);
    let task = next(&w.s, &runner);
    report(&w.s, &runner, &task, &end("failure"));
    settled(&w.s);
    assert_eq!(jobs(&page()), ["1 passed, 1 failed, 1 waiting"]);

    // The longest comes first, and what waits for a person last.
    push(&w, &git, &dir, &format!("{WORKFLOW}# 2\n"));
    push(&w, &git, &dir, &format!("{WORKFLOW}# 3\n"));
    assert_eq!(rows(&page()).0, ["1", "2", "3"]);
    w.s.db.execute(
        "UPDATE workflow_runs SET state = 'awaiting_approval', started_at = NULL,
             created_at = now() - interval '2 days' WHERE number = 2",
    );
    assert_eq!(rows(&page()).0, ["1", "3", "2"]);

    // What has ended moves down. Whoever looks for a state gets one list.
    let test = next(&w.s, &runner);
    assert_eq!(name(&test), "test (2)");
    report(&w.s, &runner, &test, &end("success"));
    settled(&w.s);
    let list = page();
    assert_eq!(rows(&list), (vec!["3", "2"], vec!["1"]));
    assert!(list.contains("Finished") && list.contains(&format!("hx-get=\"{RUNS}\"")));
    let chosen = part(&mut carol, &format!("{RUNS}?state=running")).body;
    assert_eq!(rows(&chosen), (vec![], vec!["3"]));
    assert!(!chosen.contains("hx-get"), "{chosen}");
}
