// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The code browser for monorepos: every directory renders its
//! README with links into its own folder; tree views show the commit that
//! last changed each entry, as `git log -1 -- <entry>` says, from a cache
//! that reconciling drops; path history is the same with and without
//! changed-path Bloom filters; Find file lists only the directory's files.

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

/// The commit links of a tree view's rows: (entry name, commit).
fn last_changes(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for row in html.split("<tr>").skip(2) {
        let Some(name) = row
            .split("</span>")
            .nth(1)
            .and_then(|r| r.split("</a>").next())
        else {
            continue;
        };
        let Some(commit) = row
            .split("/commit/")
            .nth(1)
            .and_then(|r| r.split('"').next())
        else {
            continue;
        };
        out.push((html_unescape(name.trim()), commit.to_owned()));
    }
    out
}

pub(crate) fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[test]
fn conf_git_11_last_changes_match_git_log_for_every_entry() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    for dir in ["", "apps", "apps/web", "apps/web/docs", "apps/日本"] {
        let path = if dir.is_empty() {
            "/alice/demo/tree/main".to_owned()
        } else {
            format!("/alice/demo/tree/main/{dir}")
        };
        let page = alice.get(&path);
        assert_eq!(page.status, 200, "{path}");
        let rows = last_changes(&page.body);
        let listed = git.ok(
            &w,
            &["ls-tree", "--name-only", "-z", &format!("main:{dir}")],
        );
        let names: Vec<&str> = listed.split('\0').filter(|n| !n.is_empty()).collect();
        assert_eq!(rows.len(), names.len(), "{path}: {rows:?}");
        for (name, commit) in &rows {
            let full = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            let want = git.ok(&w, &["log", "-1", "--format=%H", "main", "--", &full]);
            assert_eq!(commit, want.trim(), "{full}");
        }
        // The second view is served from the cache.
        assert_eq!(last_changes(&alice.get(&path).body), rows, "{path}");
    }
    let cached = "SELECT count(*)::text FROM tree_last_changes";
    assert_eq!(s.db.query_one(cached), "5");
    // Reconciling drops the derived rows; the page computes them again.
    let (ok, out, err) = s.slath(&["fsck", "--reconcile"], None);
    assert!(ok, "{out}{err}");
    assert_eq!(s.db.query_one(cached), "0");
    assert_eq!(alice.get("/alice/demo/tree/main/apps").status, 200);
    assert_eq!(s.db.query_one(cached), "1");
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

#[test]
fn conf_git_11_a_path_that_a_branch_lacks_keeps_the_branch_menu() {
    let s = TestServer::start();
    s.create_user("bob", PASSWORD, false);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = seed(&s, &git, d.path());
    git.ok(
        &w,
        &["push", "-q", &s.url(&DEMO), "main~3:refs/heads/older"],
    );
    let mut alice = s.login("alice", PASSWORD);
    for (path, missing, folder) in [
        ("blob/older/apps/web/new.ts", "apps/web/new.ts", "apps/web"),
        ("blame/older/apps/web/new.ts", "apps/web/new.ts", "apps/web"),
        ("tree/older/libs/a/b", "libs/a/b", ""),
        ("search/older/libs?q=main", "libs", ""),
        // Below a file, too.
        ("blob/older/README.md/x/y", "README.md/x/y", ""),
    ] {
        let r = alice.get(&format!("/alice/demo/{path}"));
        assert_eq!(r.status, 404, "{path}");
        let said = format!(
            "The branch <code><bdi>older</bdi></code> has no <code><bdi>{missing}</bdi></code>."
        );
        let back = path.replacen("older", "main", 1);
        let back = format!("href=\"/alice/demo/{back}\"");
        let up = format!("href=\"/alice/demo/tree/older/{folder}");
        let up = format!("{}\"", up.trim_end_matches('/'));
        for part in [&said, &back, &up] {
            assert!(r.body.contains(part.as_str()), "{path}: {part}\n{}", r.body);
        }
    }
    // What isn't there at all, or not for this person, isn't explained.
    let mut bob = s.login("bob", PASSWORD);
    let hidden = bob.get("/alice/demo/blob/older/apps/web/new.ts");
    let unknown = alice.get("/alice/demo/blob/no-such-branch/README.md");
    let raw = alice.get("/alice/demo/raw/older/apps/web/new.ts");
    for r in [hidden, unknown, raw] {
        assert_eq!(r.status, 404);
        assert!(!r.body.contains("has no <code>"), "{}", r.body);
    }
}

#[test]
fn conf_git_11_history_is_the_same_with_and_without_bloom_filters() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let repo = s.repo_path(&DEMO);
    git.ok(
        &repo,
        &[
            "-c",
            "commitGraph.changedPathsVersion=2",
            "commit-graph",
            "write",
            "--reachable",
            "--changed-paths",
        ],
    );
    let mut alice = s.login("alice", PASSWORD);
    for path in [
        "apps/web",
        "apps/web/docs/guide.md",
        "apps/api/main.go",
        "apps/日本",
    ] {
        let without = git.ok(
            &repo,
            &[
                "-c",
                "commitGraph.readChangedPaths=false",
                "log",
                "--format=%H",
                "main",
                "--",
                path,
            ],
        );
        let with = git.ok(&repo, &["log", "--format=%H", "main", "--", path]);
        assert_eq!(with, without, "{path}");
        let page = alice.get(&format!("/alice/demo/commits/main/{path}")).body;
        for oid in without.lines() {
            assert!(page.contains(oid), "{path}: {oid} missing");
        }
        let blame_free = git.ok(
            &repo,
            &[
                "-c",
                "commitGraph.readChangedPaths=false",
                "blame",
                "--porcelain",
                "main",
                "--",
                "apps/web/docs/guide.md",
            ],
        );
        let blame = git.ok(
            &repo,
            &[
                "blame",
                "--porcelain",
                "main",
                "--",
                "apps/web/docs/guide.md",
            ],
        );
        assert_eq!(blame, blame_free);
    }
}

#[test]
fn conf_git_11_find_file_lists_only_the_directory() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/find/main/apps/web?q=md").body;
    for want in ["README.md", "docs/guide.md", "übersicht.md"] {
        assert!(page.contains(want), "{want}: {page}");
    }
    assert!(page.contains("3 files"), "{page}");
    // Only the directory's files; the root README isn't below apps/web.
    let api = alice.get("/alice/demo/find/main/apps/api?q=md").body;
    assert!(api.contains("No file below this folder"), "{api}");
    // Words in any order, case-insensitive.
    let page = alice.get("/alice/demo/find/main?q=GUIDE+web").body;
    assert!(page.contains("apps/web/docs/guide.md"), "{page}");
    assert!(page.contains("1 file<"), "{page}");
    // Nobody else sees a private repository's files.
    let r = s.client().api(
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(&crate::fork_merge_requests::token(&s, "alice")),
        Some(&serde_json::json!({"visibility": "private"})),
    );
    assert!(r.status < 300, "{}", r.body);
    s.create_user("mallory", PASSWORD, false);
    let mut mallory = s.login("mallory", PASSWORD);
    assert_eq!(mallory.get("/alice/demo/find/main?q=md").status, 404);
    assert_eq!(mallory.get("/alice/demo/tree/main/apps").status, 404);
}

#[test]
fn conf_git_11_slow_last_changes_finish_in_the_background() {
    // The server's Git waits a second before `last-modified`, so the
    // request's limit passes whatever the machine's speed: with a bare
    // 1 ms limit, an optimized build on a fast host finished in time.
    let bin = tempfile::tempdir().unwrap();
    let slow_git = bin.path().join("git");
    std::fs::write(
        &slow_git,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = last-modified ] && sleep 1; done\nexec {} \"$@\"\n",
            slath_tests::server::git_bin().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &slow_git,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let s = TestServer::start_opts(
        &[DEMO],
        "[limits]\ntree_last_change_timeout = \"100ms\"\n",
        &[("SLATH__GIT__BINARY", slow_git.to_str().unwrap())],
    );
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/tree/main/apps").body;
    assert!(
        page.contains("the last changes are still being computed")
            && page.contains(r#"<span class="pending" aria-hidden="true">"#),
        "{page}"
    );
    assert!(
        page.contains(r#"hx-get="/alice/demo/tree/main/apps?poll=1""#),
        "{page}"
    );
    assert!(last_changes(&page).is_empty());
    // The job computes them; the table's reload is the table alone.
    let start = std::time::Instant::now();
    while s
        .db
        .query_one("SELECT count(*)::text FROM tree_last_changes")
        != "1"
    {
        assert!(start.elapsed().as_secs() < 30, "{}", s.log());
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let table = alice.request(
        "GET",
        "/alice/demo/tree/main/apps?poll=1",
        &[("HX-Request", "true")],
        None,
    );
    assert!(!table.body.contains("<html"), "{}", table.body);
    assert!(!table.body.contains("hx-get"), "{}", table.body);
    let rows = last_changes(&table.body);
    assert_eq!(rows.len(), 3, "{}", table.body);
    for (name, commit) in rows {
        let want = git.ok(
            &w,
            &[
                "log",
                "-1",
                "--format=%H",
                "main",
                "--",
                &format!("apps/{name}"),
            ],
        );
        assert_eq!(commit, want.trim());
    }
}
