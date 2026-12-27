// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the pages say about runners: whether there are enough, and which
//! jobs can't get any.

use serde_json::json;
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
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
