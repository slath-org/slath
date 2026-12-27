// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a checkout would push, with a real Git (`/usr/bin/git` or
//! `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use slath_git::checkout::Checkout;
use slath_git::{Runner, RunnerConfig};

fn git_bin() -> PathBuf {
    std::env::var_os("SLATH_TEST_GIT").map_or_else(|| "/usr/bin/git".into(), PathBuf::from)
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new(git_bin())
        .current_dir(dir)
        // Not those of whoever runs the tests.
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
        .args(args)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {said}");
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A server whose branch `main` has two files, and a clone of it.
fn clone(dir: &Path) -> (Runner, PathBuf) {
    let (server, clone) = (dir.join("server"), dir.join("clone"));
    std::fs::create_dir(&server).unwrap();
    git(&server, &["init", "-q", "-b", "main"]);
    write(&server, "a.txt", "a\n");
    write(&server, "docs/b.md", "b\n");
    write(&server, ".gitignore", "*.log\n");
    git(&server, &["add", "."]);
    git(&server, &["commit", "-q", "-m", "init"]);
    git(dir, &["clone", "-q", "server", "clone"]);
    let runner = Runner::new(RunnerConfig::new(git_bin(), dir.to_owned())).unwrap();
    (runner, clone)
}

#[tokio::test]
async fn conf_ci_20_a_checkout_knows_what_a_push_would_change() {
    let dir = tempfile::tempdir().unwrap();
    let (runner, clone) = clone(dir.path());
    // It's found from any of its directories.
    let checkout = Checkout::find(&runner, &clone.join("docs"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(checkout.root, clone.canonicalize().unwrap());
    assert_eq!(checkout.branch().await.unwrap().as_deref(), Some("main"));
    let main = checkout.on_server("main").await.unwrap().unwrap();
    assert_eq!(
        (main.name.as_str(), main.branch.as_str()),
        ("origin/main", "main")
    );
    assert!(
        checkout
            .changed_since(&main.commit)
            .await
            .unwrap()
            .is_empty()
    );

    git(&clone, &["switch", "-q", "-c", "feature/x", "origin/main"]);
    write(&clone, "committed.txt", "x\n");
    git(&clone, &["add", "."]);
    git(&clone, &["mv", "docs/b.md", "docs/c.md"]);
    git(&clone, &["commit", "-q", "-m", "Change"]);
    write(&clone, "a.txt", "changed\n");
    write(&clone, "new/ä b.txt", "x\n");
    write(&clone, "ignored.log", "x\n");
    assert_eq!(
        checkout.branch().await.unwrap().as_deref(),
        Some("feature/x")
    );
    // It follows `origin/main`, but that's not where it goes.
    assert_eq!(checkout.on_server("feature/x").await.unwrap(), None);
    let default = checkout.default_branch("feature/x").await.unwrap();
    assert_eq!(default.as_ref(), Some(&main));
    let changed = checkout.changed_since(&main.commit).await.unwrap();
    let expected = [
        "a.txt",
        "committed.txt",
        "docs/b.md",
        "docs/c.md",
        "new/ä b.txt",
    ];
    assert_eq!(changed, expected);

    // What others did on the default branch since then isn't in the push.
    let server = dir.path().join("server");
    write(&server, "later.txt", "x\n");
    git(&server, &["add", "."]);
    git(&server, &["commit", "-q", "-m", "Later"]);
    git(&clone, &["fetch", "-q"]);
    let default = checkout.default_branch("feature/x").await.unwrap().unwrap();
    assert_ne!(default.commit, main.commit);
    let left = checkout.left(&default.commit).await.unwrap();
    assert_eq!(left.as_ref(), Some(&main.commit));

    let old = checkout.commit("origin/main~1").await.unwrap();
    assert_eq!(old, Some(main.commit));
    assert_eq!(checkout.commit("nothing").await.unwrap(), None);
    // As it was, with nothing from below the directory or behind links.
    std::os::unix::fs::symlink("../a.txt", server.join("docs/link.md")).unwrap();
    write(&server, "docs/more/c.md", "c\n");
    git(&server, &["add", "."]);
    git(&server, &["commit", "-q", "-m", "More"]);
    git(&clone, &["fetch", "-q"]);
    let newest = checkout.commit("origin/main").await.unwrap().unwrap();
    let files = checkout
        .files_at(&newest, &["docs", "gone"], 100)
        .await
        .unwrap();
    let expected = [("docs/b.md".to_owned(), Some(b"b\n".to_vec()))];
    assert_eq!(files.into_iter().collect::<Vec<_>>(), expected);
    let files = checkout.files_at(&newest, &["docs"], 1).await.unwrap();
    assert_eq!(files["docs/b.md"], None);
    git(&clone, &["branch", "-f", "-q", "main", "origin/main~1"]);

    git(&clone, &["push", "-q", "origin", "feature/x"]);
    let pushed = checkout.on_server("feature/x").await.unwrap().unwrap();
    let since_push = async || checkout.changed_since(&pushed.commit).await.unwrap();
    assert_eq!(since_push().await, ["a.txt", "new/ä b.txt"]);
    // Files that Git no longer tracks are still there.
    git(&clone, &["reset", "-q", "origin/main~2"]);
    assert_eq!(since_push().await, ["a.txt", "new/ä b.txt"]);
    write(&clone, "docs/c.md", "changed\n");
    assert_eq!(since_push().await, ["a.txt", "docs/c.md", "new/ä b.txt"]);
}

#[tokio::test]
async fn a_checkout_without_a_branch_uses_the_only_one_that_fits() {
    let dir = tempfile::tempdir().unwrap();
    let (runner, clone) = clone(dir.path());
    // As jj leaves it.
    git(&clone, &["switch", "-q", "--detach"]);
    let checkout = Checkout::find(&runner, &clone).await.unwrap().unwrap();
    let branch = async || checkout.branch().await.unwrap();
    assert_eq!(branch().await.as_deref(), Some("main"));
    git(&clone, &["branch", "other"]);
    assert_eq!(branch().await, None);
    git(&clone, &["branch", "-D", "-q", "other"]);

    // With a branch at the commit that people work on, `HEAD` is the one
    // below it.
    git(&clone, &["switch", "-q", "-c", "topic"]);
    write(&clone, "new.txt", "x\n");
    git(&clone, &["add", "."]);
    git(&clone, &["commit", "-q", "-m", "Work"]);
    git(&clone, &["switch", "-q", "--detach"]);
    git(&clone, &["reset", "-q", "main"]);
    assert_eq!(branch().await.as_deref(), Some("topic"));
    // Whether other work belongs to it or to `main` isn't clear.
    write(&clone, "new.txt", "other\n");
    assert_eq!(branch().await, None);
}

#[tokio::test]
async fn a_checkout_is_found_only_where_one_is() {
    let dir = tempfile::tempdir().unwrap();
    let (runner, clone) = clone(dir.path());
    let nothing = tempfile::tempdir().unwrap();
    assert!(
        Checkout::find(&runner, nothing.path())
            .await
            .unwrap()
            .is_none()
    );

    git(&clone, &["remote", "remove", "origin"]);
    let checkout = Checkout::find(&runner, &clone).await.unwrap().unwrap();
    assert_eq!(checkout.on_server("main").await.unwrap(), None);
    assert_eq!(checkout.default_branch("main").await.unwrap(), None);

    // A new repository without a commit.
    git(nothing.path(), &["init", "-q", "-b", "main"]);
    let checkout = Checkout::find(&runner, nothing.path())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(checkout.branch().await.unwrap().as_deref(), Some("main"));
    let anything = slath_git::ObjectId::parse("1".repeat(40).as_bytes()).unwrap();
    assert_eq!(checkout.left(&anything).await.unwrap(), None);
}

/// Such as `.env`, which many never want in any repository.
#[tokio::test]
async fn conf_ci_20_what_a_person_ignores_everywhere_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let (runner, clone) = clone(dir.path());
    let changed = async || {
        let checkout = Checkout::find(&runner, &clone).await.unwrap().unwrap();
        let main = checkout.on_server("main").await.unwrap().unwrap();
        checkout.changed_since(&main.commit).await.unwrap()
    };
    for name in [".env", "usual.tmp", "a.log", "new.txt"] {
        write(&clone, name, "x\n");
    }
    assert_eq!(changed().await, [".env", "new.txt", "usual.tmp"]);
    // Where Git looks if nothing is said.
    write(dir.path(), ".config/git/ignore", "*.tmp\n");
    assert_eq!(changed().await, [".env", "new.txt"]);
    write(dir.path(), "mine", ".env\n");
    let settings = "[core]\n\texcludesFile = ~/mine\n[alias]\n\tdiff = !false\n";
    write(dir.path(), ".gitconfig", settings);
    assert_eq!(changed().await, ["new.txt", "usual.tmp"]);
    // The checkout's own setting goes before that.
    git(&clone, &["config", "core.excludesFile", "/dev/null"]);
    assert_eq!(changed().await, [".env", "new.txt", "usual.tmp"]);
}

/// Every file of a directory with its content, for comparing.
fn files(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut directories = vec![directory.to_owned()];
    while let Some(next) = directories.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    found
}

fn says(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(git_bin()).current_dir(dir).args(args).output();
    let out = out.unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn conf_ci_21_jobs_get_the_working_tree_and_leave_the_repository_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (runner, clone) = clone(dir.path());
    git(&clone, &["tag", "v1"]);
    git(&clone, &["switch", "-q", "-c", "topic/a"]);
    git(&clone, &["branch", "-q", "only-here"]);
    let checkout = Checkout::find(&runner, &clone).await.unwrap().unwrap();
    let head = says(&clone, &["rev-parse", "HEAD"]);

    // Everything is committed, so it's the commit that a push would bring.
    let clean = dir.path().join("clean.git");
    let snapshot = checkout.snapshot(&clean, "refs/heads/topic/a", None);
    let snapshot = snapshot.await.unwrap();
    assert_eq!(snapshot.commit.as_str(), head);

    write(&clone, "a.txt", "changed\n");
    write(&clone, "new.txt", "new\n");
    write(&clone, "ignored.log", "x\n");
    write(&clone, "staged.txt", "staged\n");
    git(&clone, &["add", "staged.txt"]);
    write(&clone, "staged.txt", "staged, then changed\n");
    std::fs::remove_file(clone.join("docs/b.md")).unwrap();
    let before = files(&clone);
    let copy = dir.path().join("copy.git");
    let snapshot = checkout.snapshot(&copy, "refs/heads/topic/a", Some("origin"));
    let snapshot = snapshot.await.unwrap();
    assert_eq!(files(&clone), before, "nothing in the checkout has changed");
    assert_ne!(snapshot.commit.as_str(), head);
    assert_eq!(snapshot.head.unwrap().as_str(), head);
    let refs = says(&copy, &["for-each-ref", "--format=%(refname)"]);
    let expected = ["refs/heads/main", "refs/heads/topic/a", "refs/tags/v1"];
    assert_eq!(refs.lines().collect::<Vec<_>>(), expected);

    // As the checkout of a job fetches it: only this commit.
    let job = dir.path().join("job");
    std::fs::create_dir(&job).unwrap();
    git(&job, &["init", "-q"]);
    let url = format!("file://{}", copy.display());
    let commit = snapshot.commit.as_str();
    git(&job, &["fetch", "-q", "--depth=1", &url, commit]);
    git(&job, &["checkout", "-q", "--detach", commit]);
    let tracked = says(&job, &["ls-files"]);
    let expected = [".gitignore", "a.txt", "new.txt", "staged.txt"];
    assert_eq!(tracked.lines().collect::<Vec<_>>(), expected);
    let read = |name: &str| std::fs::read_to_string(job.join(name)).unwrap();
    assert_eq!(read("a.txt"), "changed\n");
    assert_eq!(read("staged.txt"), "staged, then changed\n");
}

#[tokio::test]
async fn conf_ci_21_a_repository_without_commits_can_run_jobs_too() {
    let dir = tempfile::tempdir().unwrap();
    let new = dir.path().join("new");
    std::fs::create_dir(&new).unwrap();
    git(&new, &["init", "-q", "-b", "main"]);
    write(&new, "a.txt", "a\n");
    let runner = Runner::new(RunnerConfig::new(git_bin(), dir.path().to_owned())).unwrap();
    let checkout = Checkout::find(&runner, &new).await.unwrap().unwrap();
    let copy = dir.path().join("copy.git");
    let snapshot = checkout.snapshot(&copy, "refs/heads/main", None).await;
    let snapshot = snapshot.unwrap();
    assert_eq!(snapshot.head, None);
    let commit = format!("{}:a.txt", snapshot.commit);
    assert_eq!(says(&copy, &["show", &commit]), "a");
}
