// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lists of what runs right now, of a repository and an organization.

use serde_json::json;
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_pages::part;
use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_secret_repos::{acme, move_demo};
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

#[test]
fn conf_ci_23_an_organization_lists_only_what_its_reader_can_see() {
    const PAGE: &str = "/acme/-/runs";
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    acme(&w);
    move_demo(&w, "acme");
    w.s.db.execute(
        "INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, trust, contexts, state, created_at)
         SELECT gen_random_uuid(), p.id, 7, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, trust, contexts, 'waiting',
             r.created_at + CASE p.name WHEN 'one' THEN interval '1 s' ELSE interval '2 s' END
         FROM workflow_runs r, repositories p WHERE p.name IN ('one', 'two')",
    );
    let mut nobody = w.s.client();
    let [mut alice, mut bob, mut dave] =
        ["alice", "bob", "dave"].map(|who| w.s.login(who, PASSWORD));
    let mut seen = || {
        let all = [&mut alice, &mut bob, &mut dave, &mut nobody];
        all.map(|who| {
            let page = part(who, PAGE).body;
            assert_eq!(
                rows(&page).0.is_empty(),
                page.contains("Nothing is running.")
            );
            // The others aren't mentioned at all.
            let named = ["demo", "one", "two"].map(|repo| page.contains(&format!("/acme/{repo}/")));
            let listed = ["demo-1", "one-7", "two-7"].map(|row| rows(&page).0.contains(&row));
            assert_eq!(named, listed, "{page}");
            rows(&page).0.join(" ")
        })
    };
    let set = |what: &str| w.s.db.execute(&format!("UPDATE repositories SET {what}"));
    let all = "demo-1 one-7 two-7";
    // Alice owns it, and Bob works on `demo`.
    assert_eq!(seen(), [all, "demo-1", "", ""]);
    set("visibility = 'internal' WHERE name = 'one'");
    set("visibility = 'public' WHERE name = 'two'");
    assert_eq!(seen(), [all, all, "one-7 two-7", "two-7"]);
    // A fork whose owner can't read its parent anymore is hidden from all.
    set("state = 'locked', visibility = 'internal' WHERE name IN ('demo', 'one')");
    assert_eq!(seen(), ["two-7"; 4]);

    assert_eq!(nobody.get("/alice/-/runs").status, 404, "a person has none");
    assert!(bob.get(PAGE).body.contains("<h1>Running now</h1>"));
}

/// An agent learns in the call that it makes for each round whether it's
/// too early for the next one.
#[test]
fn conf_ci_23_an_iteration_says_what_still_runs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let runner = register(&w, &json!({}));
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "x")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", WORKFLOW)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let body = json!({"title": "Add checks", "source_branch": "topic"});
    let r = w.api(&w.bob, "POST", "/merge-requests", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
    let path = format!("/merge-requests/{}/iteration", r.json()["number"]);
    settled(&w.s);
    let open = || {
        let r = w.api(&w.carol, "GET", &path, None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["open_runs"].clone()
    };
    let build = next(&w.s, &runner);
    let run = json!({"number": 1, "name": "Checks", "event": "push", "state": "running",
        "jobs": {"passed": 0, "failed": 0, "running": 1, "waiting": 1}, "estimate": null});
    assert_eq!(open(), json!([run]));
    // The two combinations of `test` never start.
    report(&w.s, &runner, &build, &end("failure"));
    settled(&w.s);
    assert_eq!(open(), json!([]));
}
