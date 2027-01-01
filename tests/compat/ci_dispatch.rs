// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting a CI workflow by hand through the API.

use serde_json::{Value, json};
use slath_tests::http::{Client, submit};
use slath_tests::server::{GitClient, PASSWORD};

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

#[test]
fn conf_ci_01_the_form_has_the_inputs_of_the_workflow() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let files = [
        (".slath/workflows/a.yml", PUSH),
        (".slath/workflows/release.yml", RELEASE),
    ];
    commit(&git, &dir, &[("Makefile", "x")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    git.ok(&dir, &["checkout", "-qb", "release"]);
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:release"]);
    settled(&w.s);
    let (runs, new) = ("/alice/demo/runs", "/alice/demo/runs/new");

    // Only for those who may use it.
    let mut carol = w.s.login("carol", PASSWORD);
    assert!(!carol.get(runs).body.contains(new));
    assert_eq!(carol.get(new).status, 404);
    let mut dave = w.s.login("dave", PASSWORD);
    assert_eq!(dave.get(new).status, 404);

    let mut bob = w.s.login("bob", PASSWORD);
    assert!(bob.get(runs).body.contains(new));
    // The default branch has no workflow at all.
    let page = bob.get(new).body;
    assert!(page.contains("No workflow here can be started by hand"));
    let on_branch = format!("{new}?ref=refs%2Fheads%2Frelease");
    let page = bob.get(&on_branch).body;
    for part in [
        "<option value=\"refs/heads/release\" selected>release</option>",
        "<option value=\".slath/workflows/release.yml\" selected>Release</option>",
        "What to call it",
        "<option value=\"beta\">beta</option>",
        "don’t enter secrets",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    // The one for pushes isn't offered.
    assert!(!page.contains("workflows/a.yml"));
    let checkbox = page
        .split("type=\"checkbox\" name=\"inputs.dry-run\"")
        .nth(1);
    let checkbox = checkbox.unwrap().split('>').next().unwrap();
    assert!(checkbox.contains("checked"), "{checkbox}");

    // What's wrong stands at its field, and nothing that was entered is lost.
    let start = |bob: &mut Client, fields: &[(&str, &str)]| {
        let mut all = vec![
            ("ref", "refs/heads/release"),
            ("workflow", ".slath/workflows/release.yml"),
        ];
        all.extend(fields);
        submit(bob, &on_branch, new, &all)
    };
    let off = ("inputs.dry-run", "false");
    let r = start(
        &mut bob,
        &[off, ("inputs.channel", "beta"), ("inputs.count", "many")],
    );
    assert_eq!(r.status, 422);
    for part in [
        "id=\"inputs.version-error\"",
        "href=\"#inputs.count\"",
        "value=\"many\"",
        "<option value=\"beta\" selected>beta</option>",
    ] {
        assert!(r.body.contains(part), "{part}: {}", r.body);
    }
    assert_eq!(count(&w), "0");

    // A checkbox that's on comes after the hidden field for off.
    let on = ("inputs.dry-run", "true");
    let r = start(&mut bob, &[off, on, ("inputs.version", "1 <b>")]);
    assert_eq!(r.status, 303, "{}", r.body);
    let run = r.header("location").unwrap().to_owned();
    let page = carol.get(&run).body;
    assert!(
        page.contains("<dt>version</dt><dd><code>1 &#60;b&#62;</code></dd>"),
        "{page}"
    );
    assert!(page.contains("<dt>dry-run</dt><dd><code>true</code></dd>"));
    let number = run.rsplit('/').next().unwrap();
    let details = w
        .api(&w.carol, "GET", &format!("/runs/{number}"), None)
        .json();
    assert_eq!(details["inputs"]["version"], "1 <b>");
    let r = start(&mut bob, &[off, ("inputs.version", "2")]);
    assert_eq!(r.status, 303);
    let run = r.header("location").unwrap().to_owned();
    assert!(
        carol
            .get(&run)
            .body
            .contains("<dt>dry-run</dt><dd><code>false</code></dd>")
    );
}
