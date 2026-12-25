// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! People approve runs with code that nobody has vouched for.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_mr_runs::{open_from_fork, update};
use crate::ci_runs::{CONFIG, commit, settled};
use crate::work_orders::{World, token};

const CHECK: &str = "\
name: Check
on: {pull_request: {types: [opened, synchronize, reopened, closed]}}
concurrency: one
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

/// The number and state of each run, and who approved it.
fn runs(w: &World) -> Vec<String> {
    settled(&w.s);
    let runs = w.api(&w.alice, "GET", "/runs", None).json();
    let mut runs: Vec<String> = runs["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            let by = run["approved_by"].as_str().unwrap_or("-");
            format!("{} {} {by}", run["number"], run["state"].as_str().unwrap())
        })
        .collect();
    runs.reverse();
    runs
}

fn approve(w: &World, who: &str, number: i32) -> (u16, Value) {
    let r = w.api(who, "POST", &format!("/runs/{number}/approve"), None);
    (r.status, r.json())
}

#[test]
fn conf_ci_03_people_who_may_write_approve_external_runs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (dave, _) = open_from_fork(&w, &git, &tmp.path().join("work"), CHECK);
    assert_eq!(runs(&w), ["1 awaiting_approval -"]);
    // Neither the author, nor who only reads, nor a bot that may write.
    let reads = token(&w.s, "bob", &["repo:read"]);
    for who in [&dave, &w.carol, &w.agent, &reads] {
        assert_eq!(approve(&w, who, 1).0, 403);
    }
    assert_eq!(approve(&w, &w.bob, 2).0, 404);
    assert_eq!(runs(&w), ["1 awaiting_approval -"]);
    let (status, run) = approve(&w, &w.bob, 1);
    assert_eq!((status, &run["approved_by"]), (200, &json!("bob")));
    assert_eq!(runs(&w), ["1 running bob"]);
    let queued = "SELECT string_agg(concat_ws(' ', state, trust), ', ') FROM ci_jobs";
    assert_eq!(w.s.db.query_one(queued), "queued external");
    // Once more does no harm, and the first approval stays.
    assert_eq!(approve(&w, &w.alice, 1).0, 200);
    assert_eq!(runs(&w), ["1 running bob"]);
    let audited =
        "SELECT string_agg(data::text, ' ') FROM audit_events WHERE action = 'ci.approve'";
    assert!(w.s.db.query_one(audited).contains("\"runs\": [1]"));
}

#[test]
fn conf_ci_03_an_approval_counts_for_one_commit() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (_, of_dave) = open_from_fork(&w, &git, &dir, CHECK);
    assert_eq!(approve(&w, &w.bob, 1).0, 200);
    assert_eq!(runs(&w), ["1 running bob"]);
    // The same code again.
    update(&w, &w.alice, json!({"state": "closed"}));
    let two = ["1 running bob", "2 waiting bob"];
    assert_eq!(runs(&w), two, "one at a time, as its workflow says");
    update(&w, &w.alice, json!({"state": "open"}));
    let three = ["1 running bob", "2 cancelled bob", "3 waiting bob"];
    assert_eq!(runs(&w), three);
    // Other code.
    commit(&git, &dir, &[("a.txt", "a")]);
    git.ok(&dir, &["push", "-q", &of_dave, "topic"]);
    let four = [&three[..], &["4 awaiting_approval -"]].concat();
    assert_eq!(runs(&w), four);
    // Nobody has to look at what has been replaced.
    commit(&git, &dir, &[("a.txt", "b")]);
    git.ok(&dir, &["push", "-q", &of_dave, "topic"]);
    let five = [&three[..], &["4 cancelled -", "5 awaiting_approval -"]].concat();
    assert_eq!(runs(&w), five);
    assert_eq!(approve(&w, &w.alice, 4).0, 200);
    assert_eq!(runs(&w), five, "an old approval doesn't count for new code");
    assert_eq!(approve(&w, &w.alice, 5).0, 200);
    let last = [
        "1 running bob",
        "2 cancelled bob",
        "3 cancelled bob",
        "4 cancelled -",
        "5 waiting alice",
    ];
    assert_eq!(runs(&w), last);
}
