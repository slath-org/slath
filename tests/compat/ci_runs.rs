// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs that a push starts: which workflows, for whom, and what their
//! jobs become. No runner takes the jobs here.

use std::path::Path;

use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::fork_merge_requests::{eventually, http_url};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_refs_per_push = 3\n";

const TESTS: &str = "\
name: Tests
on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    needs: build
    strategy: {matrix: {v: [1, 2]}}
    runs-on: linux
    steps: [{run: 'make test'}]
  nightly: {if: github.event_name == 'schedule', runs-on: linux, steps: [{run: x}]}
  after: {needs: nightly, runs-on: linux, steps: [{run: x}]}
";

const DOCS: &str = "\
on: {push: {paths: ['docs/**']}}
jobs: {docs: {runs-on: linux, steps: [{run: 'make docs'}]}}
";

/// All runs, one per line: number, file, ref, trust, and state.
fn runs(s: &TestServer) -> String {
    s.db.query_one(
        "SELECT coalesce(string_agg(concat_ws(' ', number, workflow_path, convert_from(ref, 'UTF8'),
             trust, state), E'\\n' ORDER BY number), '') FROM workflow_runs",
    )
    .replace(".slath/workflows/", "")
    .replace("refs/", "")
}

/// Waits until everything that pushes have set off is done.
fn settled(s: &TestServer) -> String {
    eventually(s, "jobs are still open", || {
        s.db.query_one("SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running')") == "0"
    });
    runs(s)
}

fn commit(git: &GitClient, dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git.ok(dir, &["add", "."]);
    git.ok(dir, &["commit", "-qm", "change"]);
}

/// A clone of the demo repository that pushes as the owner of a token.
fn clone(w: &World, git: &GitClient, dir: &Path) {
    let url = http_url(&w.s, &w.alice, "alice/demo");
    git.ok(dir.parent().unwrap(), &["clone", "-q", &url, "work"]);
}

#[test]
fn conf_ci_01_a_push_starts_runs_and_queues_what_can_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    // Pushes, and lists the files and refs of the runs that this starts.
    let mut known = 0;
    let mut push = |refs: &[&str]| {
        git.ok(&dir, &[&["push", "-q", "origin"], refs].concat());
        let all = settled(&w.s);
        let new: Vec<&str> = all.lines().skip(known).collect();
        known += new.len();
        let mut new: Vec<String> = new
            .iter()
            .map(|run| run.split(' ').skip(1).take(2).collect::<Vec<_>>().join(" "))
            .collect();
        new.sort_unstable();
        new
    };
    commit(
        &git,
        &dir,
        &[
            (".slath/workflows/docs.yml", DOCS),
            (".slath/workflows/tests.yml", TESTS),
            // Read only if the repository wants it.
            (".github/workflows/release.yml", TESTS),
        ],
    );
    // The first branch has nothing that tells what's new.
    let both = |name: &str| [format!("docs.yml {name}"), format!("tests.yml {name}")];
    assert_eq!(push(&["HEAD:main"]), both("heads/main"));
    let commit_of = |rev: &str| git.ok(&dir, &["rev-parse", rev]).trim().to_owned();
    let of_tests = "FROM workflow_runs r JOIN workflow_jobs j ON j.run_id = r.id
         LEFT JOIN ci_jobs c ON c.run_id = r.id AND c.key = j.key WHERE r.workflow_name = 'Tests'";
    let jobs = w.s.db.query_one(&format!(
        "SELECT string_agg(concat_ws(' ', j.key, j.outcome, c.context, c.state, c.labels,
             c.timeout_minutes), ', ' ORDER BY j.position) {of_tests}"
    ));
    assert_eq!(
        jobs,
        "build ci/Tests/build queued {linux} 360, test, nightly skipped, after skipped"
    );
    let github = w.s.db.query_one(&format!(
        "SELECT DISTINCT concat_ws(' ', contexts->'github'->>'actor', contexts->'github'->>'sha')
         {of_tests}"
    ));
    assert_eq!(github, format!("alice {}", commit_of("HEAD")));

    // Agents push new branches all the time: what counts is what they
    // change compared with the default branch.
    commit(&git, &dir, &[("src/a.c", "a")]);
    assert_eq!(push(&["HEAD:topic"]), ["tests.yml heads/topic"]);
    commit(&git, &dir, &[("docs/a.md", "a")]);
    assert_eq!(push(&["HEAD:topic"]), both("heads/topic"));
    commit(&git, &dir, &[("src/a.c", "b")]);
    assert_eq!(push(&["HEAD:topic"]), ["tests.yml heads/topic"]);
    assert_eq!(push(&["HEAD:other"]), both("heads/other"));

    // A tag that points to a tag runs its commit. Deleting starts nothing.
    git.ok(&dir, &["tag", "-am", "one", "v1"]);
    git.ok(&dir, &["tag", "-am", "two", "v2", "v1"]);
    assert_eq!(push(&["v2", ":topic"]), both("tags/v2"));
    let commits = w.s.db.query_one(
        "SELECT string_agg(DISTINCT commit_oid, ' ') FROM workflow_runs WHERE ref = 'refs/tags/v2'",
    );
    assert_eq!(commits, commit_of("HEAD"));

    // The commit of a run stays, also if its branch is gone.
    let pinned = w.s.db.query_one(
        "SELECT string_agg('refs/slath/ci/' || id || ' ' || commit_oid, E'\\n') FROM workflow_runs",
    );
    let bare = w.s.repo_path(&DEMO);
    for pin in pinned.lines() {
        let (name, commit) = pin.split_once(' ').unwrap();
        assert_eq!(
            git.ok(&bare, &["rev-parse", "--verify", name]).trim(),
            commit
        );
    }

    // A push of many branches, like that of a mirror, starts no flood.
    let many: Vec<String> = (0..5).map(|n| format!("HEAD:b{n}")).collect();
    let mut many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(push(&many).is_empty());
    many.push("HEAD:main");
    git.ok(&dir, &["commit", "-q", "--amend", "-m", "again"]);
    many.insert(0, "-f");
    assert_eq!(push(&many), both("heads/main"));
}

#[test]
fn conf_ci_08_only_people_who_may_write_are_trusted() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    let push = |token: &str, branch: &str| {
        let url = http_url(&w.s, token, "alice/demo");
        git.ok(&dir, &["push", "-q", &url, &format!("HEAD:{branch}")]);
        settled(&w.s).lines().last().unwrap().to_owned()
    };
    assert_eq!(push(&w.bob, "bob"), "1 tests.yml heads/bob trusted waiting");
    // Nothing of a bot's push is planned until a person agrees.
    let bot = push(&w.agent, "agent");
    assert_eq!(bot, "2 tests.yml heads/agent external awaiting_approval");
    let jobs = "SELECT count(*)::text FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
                WHERE r.number = 2";
    assert_eq!(w.s.db.query_one(jobs), "0");
    w.s.db
        .execute("UPDATE repositories SET trust_bot_runs = true");
    let bot = push(&w.agent, "agent-2");
    assert_eq!(bot, "3 tests.yml heads/agent-2 trusted waiting");
}

#[test]
fn conf_ci_05_a_broken_workflow_is_a_run_that_says_so() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let broken = "on: push\njobs: {a: {runs-on: x, steps: [{uses: 'docker://a'}]}}\n";
    commit(&git, &dir, &[(".slath/workflows/a.yml", broken)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(settled(&w.s), "1 a.yml heads/main trusted error");
    let error = w.s.db.query_one("SELECT error FROM workflow_runs");
    assert!(error.starts_with("2:"), "{error}");
}

/// Off by default: nothing is read or stored.
#[test]
fn without_ci_a_push_starts_nothing() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(settled(&w.s), "");
}
