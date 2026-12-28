// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs that merge requests start, and whose code they trust. No runner
//! takes the jobs here.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::fork_merge_requests::{fork, http_url};
use crate::work_orders::{World, token};

const CHECK: &str = "\
name: Check
on: {pull_request: {types: [opened, synchronize, reopened, ready_for_review, closed]}}
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

const DOCS: &str = "\
name: Docs
on: {merge_request: {branches: [main], paths: ['docs/**']}}
jobs: {docs: {runs-on: linux, steps: [{run: 'make docs'}]}}
";

const BOTH: &str = "\
name: Both
on: [push, pull_request]
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

/// The first merge request, since issues have numbers of the same series and
/// there is one.
pub(crate) const MR: &str = "/merge-requests/2";

/// The runs after the first `known`, sorted, since the triggers of several
/// events are worked on at the same time.
fn new_runs(w: &World, known: &mut usize) -> Vec<String> {
    settled(&w.s);
    let all = w.s.db.query_one(
        "SELECT coalesce(string_agg(concat_ws(' ', workflow_name, event,
             contexts->'github'->'event'->>'action', revision, trust), E'\\n' ORDER BY number), '')
         FROM workflow_runs",
    );
    let mut new: Vec<String> = all.lines().skip(*known).map(str::to_owned).collect();
    *known += new.len();
    new.sort_unstable();
    new
}

pub(crate) fn open(w: &World, who: &str, body: Value) {
    let r = w.api(who, "POST", "/merge-requests", Some(body));
    assert_eq!(r.status, 201, "{}", r.body);
}

pub(crate) fn update(w: &World, who: &str, body: Value) {
    let r = w.api(who, "PATCH", MR, Some(body));
    assert!(r.status < 300, "{}", r.body);
}

/// Alice pushes a file to `main`.
fn move_main(git: &GitClient, dir: &Path, file: &str) {
    git.ok(dir, &["switch", "-q", "main"]);
    commit(git, dir, &[(file, "x")]);
    git.ok(dir, &["push", "-q", "origin", "main"]);
}

/// Clicks "Update branch".
fn update_branch(w: &World, who: &str) {
    let head = w.api(who, "GET", MR, None).json()["head_oid"].clone();
    let body = json!({"method": "rebase", "expected_head_oid": head});
    let r = w.api(who, "POST", &format!("{MR}/update-branch"), Some(body));
    assert!(r.status < 300, "{}", r.body);
}

#[test]
fn conf_ci_01_merge_requests_start_runs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "x")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let url = http_url(&w.s, &w.bob, "alice/demo");
    git.ok(&dir, &["switch", "-qc", "topic"]);
    let files = [
        (".slath/workflows/check.yml", CHECK),
        (".slath/workflows/docs.yml", DOCS),
    ];
    commit(&git, &dir, &files);
    let push = || git.ok(&dir, &["push", "-q", &url, "topic"]);
    push();
    let mut known = 0;
    let mut new = || new_runs(&w, &mut known);
    assert!(new().is_empty(), "a push isn't a merge request");

    let body = json!({"title": "Add x", "source_branch": "topic", "draft": true});
    open(&w, &w.bob, body);
    assert_eq!(new(), ["Check pull_request opened 1 trusted"]);
    let run = w.api(&w.carol, "GET", "/runs/1", None).json();
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(run["commit_oid"], json!(head));
    assert_eq!(run["ref"], "refs/merge-requests/2/head");
    assert_eq!(
        (&run["event"], &run["actor"]),
        (&json!("pull_request"), &json!("bob"))
    );
    let github = w.s.db.query_one(
        "SELECT concat_ws(' ', g->>'head_ref', g->>'base_ref', g->'event'->'pull_request'->>'title',
             g->'event'->'pull_request'->'head'->'repo'->>'full_name')
         FROM (SELECT contexts->'github' AS g FROM workflow_runs) r",
    );
    assert_eq!(github, "topic main Add x alice/demo");
    // Nothing under docs/ has changed.
    let statuses = w.api(&w.bob, "GET", &format!("/commits/{head}/statuses"), None);
    let statuses = statuses.json();
    let mut shown: Vec<_> = statuses.as_array().unwrap().iter().collect();
    shown.sort_unstable_by_key(|s| s["context"].to_string());
    let shown: Vec<_> = shown.iter().map(|s| (&s["context"], &s["state"])).collect();
    assert_eq!(
        shown,
        [
            (&json!("ci/Check/build"), &json!("pending")),
            (&json!("ci/Docs/docs"), &json!("skipped")),
        ]
    );

    // What counts for `paths` is all that the merge request changes.
    commit(&git, &dir, &[("docs/a.md", "a")]);
    push();
    let both = |action: &str, revision: u32| {
        ["Check", "Docs"].map(|name| format!("{name} pull_request {action} {revision} trusted"))
    };
    assert_eq!(new(), both("synchronize", 2));
    commit(&git, &dir, &[("a.txt", "a")]);
    push();
    assert_eq!(new(), both("synchronize", 3));

    update(&w, &w.bob, json!({"draft": false}));
    assert_eq!(new(), ["Check pull_request ready_for_review 3 trusted"]);
    update(&w, &w.bob, json!({"title": "Add y"}));
    let r = w.api(
        &w.bob,
        "POST",
        &format!("{MR}/comments"),
        Some(json!({"body": "Hi"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert!(new().is_empty(), "nothing that workflows can start on");
    update(&w, &w.bob, json!({"state": "closed"}));
    assert_eq!(new(), ["Check pull_request closed 3 trusted"]);
    // It takes over what was pushed meanwhile, and runs that.
    commit(&git, &dir, &[("b.txt", "b")]);
    push();
    assert!(new().is_empty(), "it's closed");
    update(&w, &w.bob, json!({"state": "open"}));
    let mut expected = [both("reopened", 4), both("synchronize", 4)].concat();
    expected.sort_unstable();
    assert_eq!(new(), expected);
}

#[test]
fn conf_ci_08_a_click_does_not_vouch_for_code() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    // Bots can't change workflows, but whatever these run, such as `make`.
    commit(&git, &dir, &[(".slath/workflows/both.yml", BOTH)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let mut known = 0;
    let mut new = || new_runs(&w, &mut known);
    assert_eq!(new(), ["Both push trusted"]);
    git.ok(&dir, &["switch", "-qc", "topic"]);
    commit(&git, &dir, &[("Makefile", "x")]);
    let of_agent = http_url(&w.s, &w.agent, "alice/demo");
    git.ok(&dir, &["push", "-q", &of_agent, "topic"]);
    assert_eq!(new(), ["Both push external"]);
    // Alice opens it, and updates the branch: it's still the bot's code.
    open(
        &w,
        &w.alice,
        json!({"title": "Add x", "source_branch": "topic"}),
    );
    assert_eq!(new(), ["Both pull_request opened 1 external"]);
    move_main(&git, &dir, "a.txt");
    assert_eq!(new(), ["Both push trusted"]);
    update_branch(&w, &w.alice);
    let again = [
        "Both pull_request synchronize 2 external",
        "Both push external",
    ];
    assert_eq!(new(), again);

    // Pushing does vouch: she has the code in front of her.
    git.ok(&dir, &["fetch", "-q", "origin"]);
    git.ok(&dir, &["switch", "-qC", "topic", "origin/topic"]);
    commit(&git, &dir, &[("b.txt", "b")]);
    git.ok(&dir, &["push", "-q", "origin", "topic"]);
    let trusted = |revision: u32| {
        [
            format!("Both pull_request synchronize {revision} trusted"),
            "Both push trusted".to_owned(),
        ]
    };
    assert_eq!(new(), trusted(3));
    // From there on, updating it by a click is fine.
    move_main(&git, &dir, "c.txt");
    assert_eq!(new(), ["Both push trusted"]);
    update_branch(&w, &w.bob);
    assert_eq!(new(), trusted(4));

    // Merging vouches too, also for a bot's code.
    git.ok(&dir, &["switch", "-qC", "again", "main"]);
    commit(&git, &dir, &[("d.txt", "d")]);
    git.ok(&dir, &["push", "-q", &of_agent, "again"]);
    assert_eq!(new(), ["Both push external"]);
    open(
        &w,
        &w.agent,
        json!({"title": "Add y", "source_branch": "again"}),
    );
    assert_eq!(new(), ["Both pull_request opened 1 external"]);
    let ready = Some(json!({"draft": false}));
    let r = w.api(&w.agent, "PATCH", "/merge-requests/3", ready);
    assert!(r.status < 300, "{}", r.body);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let body = json!({"method": "merge", "expected_head_oid": head});
    let r = w.api(&w.bob, "POST", "/merge-requests/3/merge", Some(body));
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(new(), ["Both push trusted"]);
}

/// Dave, who may only read alice/demo, pushes a workflow to the branch
/// `topic` of a fork. `dir` has it checked out. Returns Dave's token and the
/// address of the fork.
pub(crate) fn push_to_fork(
    w: &World,
    git: &GitClient,
    dir: &Path,
    workflow: &str,
) -> (String, String) {
    clone(w, git, dir);
    commit(git, dir, &[("README", "x")]);
    git.ok(dir, &["push", "-q", "origin", "HEAD:main"]);
    let r = w.api(&w.alice, "PATCH", "", Some(json!({"visibility": "public"})));
    assert!(r.status < 300, "{}", r.body);
    let dave = token(&w.s, "dave", &["repo:write", "mrs:write"]);
    fork(&w.s, &dave, json!({"namespace": "dave"}), "/dave/demo/fork");
    git.ok(dir, &["switch", "-qc", "topic"]);
    commit(git, dir, &[(".slath/workflows/check.yml", workflow)]);
    let of_dave = http_url(&w.s, &dave, "dave/demo");
    git.ok(dir, &["push", "-q", &of_dave, "topic"]);
    (dave, of_dave)
}

/// [`push_to_fork`], and Dave opens a merge request from it.
pub(crate) fn open_from_fork(
    w: &World,
    git: &GitClient,
    dir: &Path,
    workflow: &str,
) -> (String, String) {
    let (dave, of_dave) = push_to_fork(w, git, dir, workflow);
    let body = json!({"title": "Add x", "source_repo": "dave/demo", "source_branch": "topic"});
    open(w, &dave, body);
    settled(&w.s);
    (dave, of_dave)
}

#[test]
fn conf_ci_08_forks_run_in_the_target_and_wait_for_approval() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (dave, of_dave) = open_from_fork(&w, &git, &dir, CHECK);
    let mut known = 0;
    let mut new = || new_runs(&w, &mut known);
    assert_eq!(new(), ["Check pull_request opened 1 external"]);
    let run = w.api(&w.alice, "GET", "/runs/1", None).json();
    assert_eq!(run["state"], "awaiting_approval");
    let planned =
        "SELECT (SELECT count(*) FROM ci_jobs) || ' ' || (SELECT count(*) FROM commit_statuses)";
    assert_eq!(w.s.db.query_one(planned), "0 0");
    let r =
        w.s.client()
            .api("GET", "/api/v1/repos/dave/demo/runs", Some(&dave), None);
    assert_eq!(r.json()["items"], json!([]), "the fork isn't where it runs");

    // Dave pushes something else while it's closed. Whoever reopens it
    // isn't who wrote it.
    update(&w, &w.alice, json!({"state": "closed"}));
    assert_eq!(new(), ["Check pull_request closed 1 external"]);
    commit(&git, &dir, &[("a.txt", "a")]);
    git.ok(&dir, &["push", "-q", &of_dave, "topic"]);
    update(&w, &w.alice, json!({"state": "open"}));
    let expected = [
        "Check pull_request reopened 2 external",
        "Check pull_request synchronize 2 external",
    ];
    assert_eq!(new(), expected);
    move_main(&git, &dir, "b.txt");
    assert!(new().is_empty());
    update_branch(&w, &w.alice);
    assert_eq!(new(), ["Check pull_request synchronize 3 external"]);
}
