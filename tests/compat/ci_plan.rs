// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci plan` says in a checkout what the server then does.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use slath_tests::server::{GitClient, slath_bin};

use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{next, register};
use crate::fork_merge_requests::http_url;
use crate::jj::{Jj, jj_binaries};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const CHECKS: &str = "\
name: Checks
on: {push: , pull_request: {branches: [main]}}
jobs:
  build: {runs-on: linux, steps: [{run: x}]}
  test:
    needs: build
    name: \"${{ github.event_name }} ${{ matrix.v }}\"
    strategy: {matrix: {v: [1, 2], include: [{v: 3}]}}
    runs-on: linux
    steps: [{run: x}]
  main: {if: github.ref_name == 'main', runs-on: linux, steps: [{run: x}]}
  after-main: {needs: main, runs-on: linux, steps: [{run: x}]}
  alarm: {needs: test, if: failure(), runs-on: linux, steps: [{run: x}]}
  report: {needs: [test, alarm], if: always(), runs-on: linux, steps: [{run: x}]}
";

/// The jobs that run, by the names of their statuses.
fn plan(dir: &Path, args: &[&str]) -> BTreeSet<String> {
    let out = Command::new(slath_bin())
        .args(["ci", "plan", "--output", "json"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{said}");
    let plan: Value = serde_json::from_str(&said).unwrap();
    let list = |of: &Value, name: &str| of[name].as_array().unwrap().clone();
    let jobs = list(&plan, "workflows").into_iter();
    let jobs = jobs.flat_map(|workflow| list(&workflow, "jobs"));
    let runs = jobs.flat_map(|job| list(&job, "runs"));
    let status = |run: Value| run["status"].as_str().unwrap().to_owned();
    runs.map(status).collect()
}

/// Runs everything that waits, and returns which jobs of a commit ran.
fn ran(w: &World, runner: &str, commit: &str) -> BTreeSet<String> {
    settled(&w.s);
    loop {
        let task = next(&w.s, runner);
        if task.is_null() {
            break;
        }
        report(&w.s, runner, &task, &end("success"));
        settled(&w.s);
    }
    let found = w.s.db.query_one(&format!(
        "SELECT coalesce(string_agg(DISTINCT context, '|'), '') FROM commit_statuses
         WHERE state = 'success' AND commit_oid = '{commit}'"
    ));
    let found = found.split('|').filter(|name| !name.is_empty());
    found.map(str::to_owned).collect()
}

fn write(dir: &Path, name: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "changed\n").unwrap();
}

#[test]
fn conf_ci_20_the_plan_names_the_jobs_that_then_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let only = |paths: &str| {
        let job = "jobs: {a: {runs-on: linux, steps: [{run: x}]}}";
        format!("on: {{push: {{paths: ['{paths}']}}}}\n{job}\n")
    };
    let files = [
        (".slath/workflows/checks.yml", CHECKS),
        (".slath/workflows/docs.yml", &only("docs/**")),
        (".slath/workflows/src.yml", &only("src/**")),
    ];
    // On the default branch, with files that aren't committed yet.
    for (path, text) in files {
        write(&dir, path);
        std::fs::write(dir.join(path), text).unwrap();
    }
    let planned = plan(&dir, &[]);
    commit(&git, &dir, &[]);
    assert_eq!(plan(&dir, &[]), planned);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let head = |dir: &Path, name: &str| git.ok(dir, &["rev-parse", name]).trim().to_owned();
    assert_eq!(ran(&w, &runner, &head(&dir, "HEAD")), planned);
    assert!(planned.contains("ci/Checks/after-main"), "{planned:?}");
    // The first push has nothing to compare with, so no path is left out.
    assert!(planned.contains("ci/docs.yml/a"), "{planned:?}");

    // A new branch, then more on it.
    git.ok(&dir, &["fetch", "-q"]);
    git.ok(&dir, &["switch", "-q", "-c", "by-git"]);
    for (file, runs, leaves) in [("docs/a.md", "docs", "src"), ("src/a.rs", "src", "docs")] {
        write(&dir, file);
        let planned = plan(&dir, &[]);
        assert!(planned.contains(&format!("ci/{runs}.yml/a")), "{planned:?}");
        assert!(
            !planned.contains(&format!("ci/{leaves}.yml/a")),
            "{planned:?}"
        );
        assert!(!planned.contains("ci/Checks/main"), "{planned:?}");
        commit(&git, &dir, &[]);
        git.ok(&dir, &["push", "-q", "origin", "by-git"]);
        assert_eq!(ran(&w, &runner, &head(&dir, "HEAD")), planned, "{file}");
    }

    // The same with jj, whose checkouts are on no branch.
    for (i, (version, bin)) in jj_binaries().into_iter().enumerate() {
        let (jj, branch) = (Jj::new(&version, &bin), format!("by-jj-{i}"));
        let dir = tmp.path().join(&branch);
        let url = http_url(&w.s, &w.alice, "alice/demo");
        let clone = ["git", "clone", "--colocate", &url, &branch];
        jj.ok(tmp.path(), &clone);
        write(&dir, "docs/a.md");
        jj.ok(&dir, &["describe", "-m", "Change"]);
        jj.ok(&dir, &["bookmark", "create", &branch, "-r", "@"]);
        let planned = plan(&dir, &[]);
        assert!(planned.contains("ci/docs.yml/a"), "{version}: {planned:?}");
        assert!(
            !planned.contains("ci/Checks/main"),
            "{version}: {planned:?}"
        );
        if !jj
            .run(&dir, &["git", "push", "--bookmark", &branch])
            .status
            .success()
        {
            jj.ok(&dir, &["git", "push", "--allow-new", "--bookmark", &branch]);
        }
        assert_eq!(ran(&w, &runner, &head(&dir, &branch)), planned, "{version}");
    }

    // A merge request runs the same commit again, for another event.
    let before = ran(&w, &runner, &head(&dir, "by-git"));
    let planned = plan(&dir, &["--event", "merge-request"]);
    let body = json!({"title": "Change", "source_branch": "by-git", "target_branch": "main"});
    let r = w.api(&w.alice, "POST", "/merge-requests", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
    let after = ran(&w, &runner, &head(&dir, "by-git"));
    let all: BTreeSet<_> = before.union(&planned).cloned().collect();
    assert_eq!(after, all);
    let is_new = |name: &&String| !before.contains(*name);
    let new: Vec<_> = planned.iter().filter(is_new).collect();
    let expected = [1, 2, 3].map(|v| format!("ci/Checks/pull_request {v}"));
    assert_eq!(new, expected.iter().collect::<Vec<_>>());
}
