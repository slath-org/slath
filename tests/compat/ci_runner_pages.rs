// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the pages say about runners: whether there are enough, which jobs
//! can't get any, and what one has worked on.

use serde_json::{Value, json};
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
use crate::ci_runners::call;
use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const PAGE: &str = "/alice/demo/settings/ci";

const TWO: &str = "\
on: push
jobs:
  build: {runs-on: linux, steps: [{run: a}]}
  train: {runs-on: [linux, gpu], steps: [{run: b}]}
";

fn words(w: &World, user: &str, path: &str) -> String {
    let r = w.s.login(user, PASSWORD).get(path);
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    words_of(&r.body)
}

/// The words of a page, without its markup.
fn words_of(page: &str) -> String {
    let mut is_tag = false;
    let text = page.replace('<', " <").replace("&#39;", "'");
    let text = text.chars().filter(|c| {
        let was_tag = is_tag;
        is_tag = *c == '<' || (is_tag && *c != '>');
        !was_tag && !is_tag
    });
    let text: String = text.collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn conf_ci_22_labels_that_no_runner_has_are_named() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let page = || words(&w, "alice", PAGE);
    assert!(!page().contains("of the last 24 hours"));
    let runner = register(&w, &json!({"labels": ["linux"]}));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let build = next(&w.s, &runner);
    let missing = "1 job waits for linux gpu since";
    let shown = page();
    let (_, why) = shown.split_once(missing).unwrap();
    assert!(why.contains("No runner has these labels."), "{why}");
    assert!(
        shown.contains("The one job of the last 24 hours waited less than 1 s for a runner."),
        "{shown}"
    );
    // One that has them but gets nothing doesn't help.
    register(&w, &json!({"name": "big", "labels": ["gpu", "linux"]}));
    assert!(!page().contains(missing));
    w.s.db
        .execute("UPDATE runners SET is_disabled = true WHERE name = 'big'");
    let shown = page();
    assert!(shown.contains(missing));
    assert!(shown.contains("The runners with these labels get no jobs."));
    report(&w.s, &runner, &build, &end("success"));
    settled(&w.s);
}

#[test]
fn conf_ci_22_runners_that_refuse_code_from_outside_are_named() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    register(&w, &json!({}));
    let workflow = "on: pull_request\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";
    open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
    let why = "The runners with these labels refuse code from outside.";
    // It waits for a person, not for a runner.
    assert!(!words(&w, "alice", PAGE).contains(why));
    assert_eq!(w.api(&w.bob, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    assert!(words(&w, "alice", PAGE).contains(why));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    assert!(!words(&w, "alice", PAGE).contains(why));
}

#[test]
fn conf_ci_22_the_page_of_a_runner_says_what_it_does_and_how_it_is_set_up() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"name": "one", "labels": ["linux"]}));
    let id = w.api(&w.alice, "GET", "/ci/runners", None).json()[0]["id"].clone();
    let path = format!("{PAGE}/runners/{}", id.as_str().unwrap());
    let shown = words(&w, "alice", &path);
    for part in [
        "No jobs in the last 24 hours.",
        "The rest is known once it has started.",
        "Not checked yet.",
        "It gets no code from people without write access",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }

    push(&w, &git, &tmp.path().join("work"), TWO);
    let build = next(&w.s, &runner);
    let tell = |path: &str, body: &Value| {
        let path = format!("/api/runner/v1/{path}");
        assert_eq!(call(&w.s, &path, Some(&runner), body).status, 200);
    };
    let about = json!({"version": "0.5.0", "jobs": 4, "containers": {
        "engine": "Podman", "version": "6.2.0", "is_rootless": true,
        "image": "debian:13", "memory_bytes": 4_294_967_296_u64, "cpu_millis": 1500,
        "processes": 4096, "disk_bytes": 21_474_836_480_u64, "may_change_users": false,
    }});
    tell("about", &about);
    let checks = json!([
        {"code": "engine.works", "status": "ok"},
        {"code": "disk.low", "status": "warn"},
    ]);
    tell("checks", &json!({"checks": checks}));
    let shown = words(&w, "alice", &path);
    for part in [
        "Running 1 job",
        "1 of 4 places in use",
        "Running: build alice/demo",
        "Podman 6.2.0, without root's rights",
        "4.0 GiB of memory, 1.5 processors, 4096 processes",
        "Little disk space is left ( disk.low )",
        "1 other check passed",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    report(&w.s, &runner, &build, &end("failure"));
    settled(&w.s);
    assert!(words(&w, "alice", &path).contains("Failed: build alice/demo"));

    // Only who manages it, and only where it belongs.
    for (user, at) in [
        ("bob", &*path),
        ("alice", "/bob/other/settings/ci/runners/x"),
    ] {
        assert_eq!(w.s.login(user, PASSWORD).get(at).status, 404, "{user} {at}");
    }
    w.s.create_user("boss", PASSWORD, true);
    let elsewhere = format!("/-/admin/ci/runners/{}", id.as_str().unwrap());
    assert_eq!(w.s.login("boss", PASSWORD).get(&elsewhere).status, 404);
}
