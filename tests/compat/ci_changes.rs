// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a merge request changes in CI, as its reviewers and agents see it.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use slath_tests::server::{GitClient, slath_bin};

use crate::ci_runs::{clone, commit};
use crate::work_orders::{World, token};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const OLD: &str = "\
name: Checks
on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test: {needs: build, runs-on: linux, steps: [{run: make test}]}
  docs: {runs-on: linux, steps: [{run: make docs}]}
";

const NEW: &str = "\
# Only the comment and the layout of build are new.
name: Checks
on: [push, pull_request]
jobs:
  build:
    runs-on: linux
    steps:
      - run: make
  test: {needs: build, runs-on: [linux, gpu], steps: [{run: make test}]}
  deploy:
    needs: test
    runs-on: linux
    permissions: {contents: write}
    steps: [{run: ./deploy, env: {KEY: '${{ secrets.KEY }}'}}]
";

const GITHUBS: &str = "on: push\njobs: {x: {runs-on: linux, steps: [{run: x}]}}\n";

/// What `slath ci plan` says about the workflows of a checkout.
fn planned(dir: &Path, args: &[&str]) -> Value {
    let args = [
        &["ci", "plan", "--output", "json", "--base", "origin/main"],
        args,
    ]
    .concat();
    let mut command = Command::new(slath_bin());
    let out = command.args(args).current_dir(dir).output().unwrap();
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    plan["changes"]["workflows"].clone()
}

fn pluck(of: &Value, keys: [&str; 2]) -> Vec<String> {
    let items = of.as_array().unwrap().iter();
    items
        .map(|item| keys.map(|key| item[key].as_str().unwrap()).join(" "))
        .collect()
}

#[test]
fn conf_ci_20_a_merge_request_says_what_it_changes_in_ci() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", OLD)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    git.ok(&dir, &["fetch", "-q"]);
    let propose = |branch: &str, files: &[(&str, &str)]| {
        git.ok(&dir, &["checkout", "-q", "-B", branch, "origin/main"]);
        commit(&git, &dir, files);
        git.ok(&dir, &["push", "-q", "origin", branch]);
        let body = json!({"title": branch, "source_branch": branch});
        let r = w.api(&w.bob, "POST", "/merge-requests", Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        format!("/merge-requests/{}", r.json()["number"])
    };
    let get = |path: &str| {
        let r = w.api(&w.carol, "GET", path, None);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.json()
    };
    let other = propose("other", &[("README", "x")]);
    assert_eq!(get(&format!("{other}/ci-changes"))["items"], json!([]));
    assert_eq!(get(&format!("{other}/iteration"))["ci_changes"], json!([]));

    let files = [
        (".slath/workflows/ci.yml", NEW),
        (".github/workflows/x.yml", GITHUBS),
    ];
    let mr = propose("topic", &files);
    let changes = || get(&format!("{mr}/ci-changes"))["items"].take();
    let found = changes();
    assert_eq!(
        pluck(&found, ["path", "change"]),
        [".slath/workflows/ci.yml changed"]
    );
    let checks = &found[0];
    let triggers = ["pull_request new", "push same"];
    assert_eq!(pluck(&checks["triggers"], ["event", "change"]), triggers);
    let jobs = ["build same", "test changed", "deploy new", "docs gone"];
    assert_eq!(pluck(&checks["jobs"], ["id", "change"]), jobs);
    let test = &checks["jobs"][1];
    assert_eq!(test["keys"], json!(["runs-on"]));
    assert_eq!(test["before"]["labels"], json!(["linux"]));
    assert_eq!(test["after"]["labels"], json!(["linux", "gpu"]));
    assert_eq!(
        (&test["before"]["line"], &test["after"]["line"]),
        (&json!(5), &json!(9))
    );
    // The name of a secret is in the file. That there's none isn't said.
    let deploy = &checks["jobs"][2];
    assert_eq!(deploy["before"], Value::Null);
    assert_eq!(deploy["after"]["secrets"], json!(["KEY"]));
    assert_eq!(deploy["after"]["permissions"]["contents"], "write");

    // An agent's round has only what differs.
    let short = get(&format!("{mr}/iteration"))["ci_changes"].take();
    assert_eq!(
        pluck(&short[0]["triggers"], ["event", "change"]),
        triggers[..1]
    );
    assert_eq!(pluck(&short[0]["jobs"], ["id", "change"]), jobs[1..]);

    // A checkout gives the same answer, before and after the repository
    // reads the other directory.
    let same = |of: Value| {
        let mut of = of;
        for workflow in of.as_array_mut().unwrap() {
            let workflow = workflow.as_object_mut().unwrap();
            let marks = ["untrusted_content", "origin"].map(|mark| workflow.remove(mark));
            assert_eq!(marks, [Some(json!(true)), Some(json!("code"))]);
        }
        of
    };
    assert_eq!(same(found), planned(&dir, &[]));
    let body = json!({"read_github_workflows": true});
    let r = w.api(&w.alice, "PATCH", "/ci/settings", Some(body));
    assert_eq!(r.status, 200, "{}", r.body);
    let found = changes();
    let both = [
        ".github/workflows/x.yml new",
        ".slath/workflows/ci.yml changed",
    ];
    assert_eq!(pluck(&found, ["path", "change"]), both);
    assert_eq!(same(found), planned(&dir, &["--with-github"]));
    let page = get(&format!("{mr}/ci-changes?limit=1"));
    assert_eq!(pluck(&page["items"], ["path", "change"]), both[..1]);
    assert!(page["next_cursor"].is_string());

    // Another revision, now with an error.
    commit(
        &git,
        &dir,
        &[(".slath/workflows/ci.yml", "on: push\njobs: 1\n")],
    );
    git.ok(&dir, &["push", "-q", "origin", "topic"]);
    let broken = &changes()[1];
    assert!(
        broken["error"].as_str().unwrap().starts_with("Line 2: "),
        "{broken}"
    );
    assert_eq!(
        (&broken["change"], &broken["jobs"]),
        (&json!("changed"), &json!([]))
    );

    // Whoever can't see the repository learns nothing.
    let dave = token(&w.s, "dave", &["repo:read"]);
    let r = w.api(&dave, "GET", &format!("{mr}/ci-changes"), None);
    assert_eq!(r.status, 404, "{}", r.body);
}
