// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The code browser for monorepos (GIT-11): every directory renders its
//! README with links into its own folder.

use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::facts::write;

/// Pushes a main branch with Unicode paths, a rename, and a merge.
fn seed(s: &TestServer, git: &GitClient, d: &std::path::Path) -> std::path::PathBuf {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README.md", b"# Demo\n");
    write(
        &w,
        "apps/web/README.md",
        b"# Web\n\nSee [the guide](docs/guide.md) and [up](../).\n",
    );
    write(&w, "apps/web/docs/guide.md", b"How to\n");
    write(&w, "apps/web/old.ts", b"export {};\n");
    write(&w, "apps/api/main.go", b"package main\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Start"]);
    write(&w, "apps/web/übersicht.md", "Überblick\n".as_bytes());
    write(&w, "apps/日本/読む.txt", "読む\n".as_bytes());
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Add Unicode paths"]);
    git.ok(&w, &["mv", "apps/web/old.ts", "apps/web/new.ts"]);
    git.ok(&w, &["commit", "-q", "-m", "Rename old.ts"]);
    // A merge: a side branch changes the guide, main the api.
    git.ok(&w, &["switch", "-q", "-c", "side", "HEAD"]);
    write(&w, "apps/web/docs/guide.md", b"How to, better\n");
    git.ok(&w, &["commit", "-q", "-am", "Improve the guide"]);
    git.ok(&w, &["switch", "-q", "main"]);
    write(&w, "apps/api/main.go", b"package main\n\nfunc main() {}\n");
    git.ok(&w, &["commit", "-q", "-am", "Add main"]);
    git.ok(&w, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    w
}

#[test]
fn conf_git_11_every_directory_renders_its_readme_with_local_links() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/tree/main/apps/web").body;
    assert!(page.contains(">Web</h1>"), "{page}");
    assert!(
        page.contains(r#"href="/alice/demo/tree/main/apps/web/docs/guide.md""#),
        "{page}"
    );
    assert!(
        page.contains(r#"href="/alice/demo/tree/main/apps""#),
        "{page}"
    );
    // A directory without one shows none.
    let api = alice.get("/alice/demo/tree/main/apps/api").body;
    assert!(!api.contains("readme-heading"), "{api}");
}
