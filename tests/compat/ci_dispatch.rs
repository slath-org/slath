// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting a CI workflow by hand through the API.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::fork_merge_requests::http_url;
use crate::work_orders::{World, token};

const RELEASE: &str = "\
name: Release
on:
  workflow_dispatch:
    inputs:
      version: {required: true, description: What to call it}
      channel: {type: choice, options: [stable, beta]}
      dry-run: {type: boolean, default: true}
      count: {type: number}
jobs:
  build: {if: inputs.dry-run, runs-on: '${{ inputs.channel }}', steps: [{run: make}]}
  publish: {if: '!inputs.dry-run', runs-on: linux, steps: [{run: make publish}]}
";

const PUSH: &str = "on: push\njobs: {a: {runs-on: linux, steps: [{run: x}]}}\n";

fn count(w: &World) -> String {
    settled(&w.s);
    w.s.db
        .query_one("SELECT count(*)::text FROM workflow_runs WHERE event = 'workflow_dispatch'")
}

#[test]
fn conf_ci_01_dispatch_starts_a_workflow_with_its_inputs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/release.yml", RELEASE)]);
    git.ok(&dir, &["tag", "-am", "one", "v1"]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main", "v1"]);
    let tagged = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    commit(&git, &dir, &[("a.txt", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(count(&w), "0");

    let start = |body: Value| {
        let r = w.api(&w.bob, "POST", "/runs", Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()
    };
    // Defaults are filled in, and the branch's commit of now is what runs.
    let run = start(json!({"workflow": "release.yml", "inputs": {"version": "1.10"}}));
    assert_eq!(run["event"], "workflow_dispatch");
    assert_eq!(
        (&run["ref"], &run["commit_oid"]),
        (&json!("refs/heads/main"), &json!(head))
    );
    assert_eq!(
        (&run["actor"], &run["state"]),
        (&json!("bob"), &json!("running"))
    );
    assert_eq!(run["jobs"][0]["tasks"][0]["labels"], json!(["stable"]));
    assert_eq!(run["jobs"][1]["state"], "skipped");
    let inputs = |of: &str| {
        w.s.db.query_one(&format!(
            "SELECT {of} FROM workflow_runs ORDER BY number DESC LIMIT 1"
        ))
    };
    let typed = inputs("(contexts->'inputs')::text");
    let typed: Value = serde_json::from_str(&typed).unwrap();
    let expected = json!({"version": "1.10", "channel": "stable", "dry-run": true, "count": null});
    assert_eq!(typed, expected);
    let of_event = inputs("(contexts->'github'->'event'->'inputs')::text");
    let of_event: Value = serde_json::from_str(&of_event).unwrap();
    assert_eq!(of_event["dry-run"], "true");

    // Values can have their own types, and a tag runs its commit.
    let body = json!({
        "workflow": ".slath/workflows/release.yml",
        "ref": "refs/tags/v1",
        "inputs": {"version": "2", "dry-run": false, "count": 3},
    });
    let run = start(body);
    assert_eq!(
        (&run["ref"], &run["commit_oid"]),
        (&json!("refs/tags/v1"), &json!(tagged))
    );
    assert_eq!(run["jobs"][0]["state"], "skipped");
    assert_eq!(run["jobs"][1]["state"], "queued");
}

#[test]
fn conf_ci_01_dispatch_refuses_what_does_not_fit_before_there_is_a_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let files = [
        (
            ".slath/workflows/broken.yml",
            "on: workflow_dispatch\njobs: 1\n",
        ),
        (".slath/workflows/push.yml", PUSH),
        (".slath/workflows/release.yml", RELEASE),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let good = json!({"workflow": "release.yml", "inputs": {"version": "1"}});
    let long = "x".repeat(65_536);
    for (body, field) in [
        (json!({"workflow": "none.yml"}), "workflow"),
        (json!({"workflow": "push.yml"}), "workflow"),
        (json!({"workflow": "broken.yml"}), "workflow"),
        (json!({"workflow": "../../README"}), "workflow"),
        (json!({"workflow": "release.yml"}), "inputs.version"),
        (
            json!({"workflow": "release.yml", "inputs": {"version": "1", "x": "1"}}),
            "inputs.x",
        ),
        (
            json!({"workflow": "release.yml", "inputs": {"version": "1", "channel": "x"}}),
            "inputs.channel",
        ),
        (
            json!({"workflow": "release.yml", "inputs": {"version": "1", "count": "x"}}),
            "inputs.count",
        ),
        (
            json!({"workflow": "release.yml", "inputs": {"version": long}}),
            "inputs",
        ),
        (json!({"workflow": "release.yml", "ref": "gone"}), "ref"),
        (json!({"workflow": "release.yml", "ref": "mr/1"}), "ref"),
        (
            json!({"workflow": "release.yml", "ref": "refs/slath/ci/x"}),
            "ref",
        ),
    ] {
        let r = w.api(&w.bob, "POST", "/runs", Some(body));
        assert_eq!(r.status, 422, "{}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], field, "{}", r.body);
    }
    // Only people who may write, and nobody else learns of the repository.
    let dave = token(&w.s, "dave", &["repo:write"]);
    let reads = token(&w.s, "bob", &["repo:read"]);
    let r = w.api(&w.agent, "POST", "/runs", Some(good.clone()));
    assert_eq!(r.status, 403, "{}", r.body);
    for (who, status) in [(&w.carol, 403), (&reads, 403), (&dave, 404)] {
        // That doesn't depend on what they send.
        for body in [&good, &json!({"workflow": 1})] {
            let r = w.api(who, "POST", "/runs", Some(body.clone()));
            assert_eq!(r.status, status, "{}", r.body);
        }
    }
    let r = w.api(&w.alice, "PATCH", "", Some(json!({"archived": true})));
    assert!(r.status < 300, "{}", r.body);
    let r = w.api(&w.bob, "POST", "/runs", Some(good));
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(count(&w), "0");
}

#[test]
fn conf_ci_08_dispatch_does_not_vouch_for_a_bots_branch() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/release.yml", RELEASE)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    commit(&git, &dir, &[("Makefile", "x")]);
    let of_agent = http_url(&w.s, &w.agent, "alice/demo");
    git.ok(&dir, &["push", "-q", &of_agent, "HEAD:topic"]);
    settled(&w.s);
    let body = json!({"workflow": "release.yml", "ref": "topic", "inputs": {"version": "1"}});
    let r = w.api(&w.alice, "POST", "/runs", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
    let run = r.json();
    assert_eq!(
        (&run["trust"], &run["state"]),
        (&json!("external"), &json!("awaiting_approval"))
    );
}
