// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Names of branches and tags that could be taken for commits.

use slath_tests::server::{DEMO, GitClient};

use crate::ci_runs::{clone, commit};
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
