// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Names of branches and tags that could be taken for commits.

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD};

use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::fork_merge_requests::http_url;
use crate::jj::{Jj, jj_binaries};
use crate::work_orders::World;

const REFUSED: &str = "a branch or tag can't be named like a commit ID";

#[test]
fn conf_sec_04_a_commit_id_always_means_its_commit() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let head = |of: &str| git.ok(&dir, &["rev-parse", of]).trim().to_owned();
    commit(&git, &dir, &[("a.txt", "the first\n")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let wanted = head("HEAD");
    commit(&git, &dir, &[("a.txt", "something else\n")]);
    let other = head("HEAD");
    git.ok(&dir, &["push", "-q", "origin", "HEAD:other"]);

    for name in [
        format!("refs/heads/{wanted}"),
        format!("refs/heads/{wanted}/a.txt"),
        format!("refs/tags/{wanted}"),
        format!("refs/heads/{}", wanted.to_uppercase()),
    ] {
        let said = git.fails(&dir, &["push", "origin", &format!("HEAD:{name}")]);
        assert!(said.contains(REFUSED), "{name}: {said}");
    }
    // Part of an ID is a name like any other.
    let short = format!("HEAD:refs/heads/{}", &wanted[..12]);
    git.ok(&dir, &["push", "-q", "origin", &short]);

    // One from before this was refused: the ID still means the commit, and
    // the branch can be moved and deleted.
    let name = format!("refs/heads/{wanted}");
    let on_server = w.s.repo_path(&DEMO);
    git.ok(&on_server, &["update-ref", &name, &other]);
    let r = w.api(&w.carol, "GET", &format!("/commits?ref={wanted}"), None);
    assert_eq!(r.json()["items"][0]["oid"], wanted.as_str(), "{}", r.body);
    commit(&git, &dir, &[("a.txt", "and again\n")]);
    git.ok(&dir, &["push", "-q", "origin", &format!("HEAD:{name}")]);
    git.ok(&dir, &["push", "-q", "origin", &format!(":{name}")]);
}

#[test]
fn conf_sec_04_jj_hears_why_a_name_like_a_commit_id_is_refused() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("a.txt", "the first\n")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    for (version, bin) in jj_binaries() {
        let (jj, tmp) = (Jj::new(&version, &bin), tempfile::tempdir().unwrap());
        let url = http_url(&w.s, &w.alice, "alice/demo");
        jj.ok(tmp.path(), &["git", "clone", &url, "work"]);
        let dir = tmp.path().join("work");
        jj.ok(&dir, &["new", "main@origin", "-m", "Something else"]);
        std::fs::write(dir.join("a.txt"), "something else\n").unwrap();
        let id = jj.show(&dir, "main@origin", "commit_id");
        jj.ok(&dir, &["bookmark", "create", &id, "-r", "@"]);
        let out = jj.run(&dir, &["git", "push", "--bookmark", &id]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {said}");
        assert!(said.contains(REFUSED), "{version}: {said}");
    }
}

/// What Git reads as a commit that's in the repository only as somebody's
/// proposal, although no branch has such a name.
fn revisions(id: &str) -> Vec<String> {
    vec![
        id.to_owned(),
        format!("main-1-g{id}"),
        format!("x-0-g{}", &id[..10]),
        format!("refs/heads/main-1-g{id}"),
        "main@{0}".to_owned(),
        "main~0".to_owned(),
        "main^{commit}".to_owned(),
        "refs/merge-requests/1/head".to_owned(),
    ]
}

#[test]
fn conf_sec_04_names_are_never_read_as_revisions() {
    const BY_HAND: &str = "on: workflow_dispatch\njobs: {a: {runs-on: linux, steps: [{run: x}]}}\n";
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/x.yml", BY_HAND)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    commit(&git, &dir, &[("a.txt", "proposed\n")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let id = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let open = |source: &str, target: &str| {
        let body = json!({"title": "t", "source_branch": source, "target_branch": target});
        w.api(&w.alice, "POST", "/merge-requests", Some(body))
    };
    let first = open("topic", "main");
    assert_eq!(first.status, 201, "{}", first.body);
    settled(&w.s);

    let refused = |what: &str, field: &str, r: slath_tests::http::Resp| {
        assert_eq!(r.status, 422, "{what}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], field, "{what}: {}", r.body);
    };
    let mut page = w.s.login("alice", PASSWORD);
    for name in revisions(&id) {
        refused(&name, "target_branch", open("topic", &name));
        refused(&name, "source_branch", open(&name, "main"));
        let to = |field: &str| Some(json!({field: name}));
        let r = w.api(&w.alice, "PATCH", "/merge-requests/1", to("target_branch"));
        refused(&name, "target_branch", r);
        let r = w.api(&w.alice, "PATCH", "", to("default_branch"));
        refused(&name, "default_branch", r);
        let start = json!({"workflow": "x.yml", "ref": name});
        refused(&name, "ref", w.api(&w.alice, "POST", "/runs", Some(start)));
        let encoded: String = name.bytes().map(|b| format!("%{b:02X}")).collect();
        let query = format!("source=topic&target={encoded}");
        let r = page.get(&format!("/alice/demo/compare?{query}"));
        assert!(!r.body.contains("proposed"), "{name}: {}", r.status);
        // As the target of a push that opens a merge request.
        git.fails(&dir, &["push", "origin", &format!("HEAD:refs/for/{name}")]);
    }
    let all: Value = w.api(&w.alice, "GET", "/merge-requests", None).json();
    assert_eq!(all["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        w.s.db.query_one("SELECT count(*)::text FROM workflow_runs"),
        "0"
    );
}

/// Earlier versions accepted any name as the default branch.
#[test]
fn conf_sec_04_settings_are_never_read_from_a_proposed_commit() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let own = "[mine]\npaths = [\"mine/**\"]\n";
    commit(&git, &dir, &[(".slath/paths.toml", own)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let id = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let has_own = |default: &str| {
        w.s.db.execute(&format!(
            "UPDATE repositories SET default_branch = '{default}' WHERE name = 'demo'"
        ));
        let r = w.api(&w.alice, "GET", "/path-classes", None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.body.contains("mine/**")
    };
    assert!(has_own("topic"));
    assert!(!has_own(&format!("main-1-g{id}")));
    assert!(!has_own(&id));
}

#[test]
fn the_default_branch_has_to_exist() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("a.txt", "a\n")]);
    let refs = ["HEAD:main", "HEAD:next", "HEAD:refs/tags/v1"];
    git.ok(&dir, &[&["push", "-q", "origin"], &refs[..]].concat());
    let set = |body: Value| w.api(&w.alice, "PATCH", "", Some(body));
    for (name, code) in [("nxet", "missing"), ("v1", "missing"), ("mr/1", "invalid")] {
        let r = set(json!({"default_branch": name, "description": "new"}));
        assert_eq!(r.status, 422, "{name}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["code"], code, "{name}: {}", r.body);
    }
    let r = set(json!({"default_branch": "next"}));
    assert_eq!(r.json()["default_branch"], "next", "{}", r.body);
    // The other settings don't depend on it, even if it's gone since.
    let on_server = w.s.repo_path(&DEMO);
    git.ok(&on_server, &["update-ref", "-d", "refs/heads/next"]);
    let r = set(json!({"description": "new"}));
    assert_eq!(r.status, 200, "{}", r.body);

    // Before the first push, any name will do.
    let api = |method: &str, path: &str, body: Value| {
        let mut client = w.s.client();
        client.api(method, path, Some(&w.alice), Some(&body))
    };
    let empty = json!({"namespace": "alice", "name": "empty", "visibility": "private"});
    let r = api("POST", "/api/v1/repos", empty);
    assert_eq!(r.status, 201, "{}", r.body);
    let trunk = json!({"default_branch": "trunk"});
    let r = api("PATCH", "/api/v1/repos/alice/empty", trunk);
    assert_eq!(r.json()["default_branch"], "trunk", "{}", r.body);
}
