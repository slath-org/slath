// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Maintenance for large repositories (GIT-13): partial clones by
//! `blob:none`, `blob:limit`, and `tree:0` work; `sparse:oid`, which makes
//! the server read a blob the client names, is refused.

use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::write;

/// Pushes a main branch with a sparse-checkout definition and a file.
fn seed(s: &TestServer, git: &GitClient, d: &std::path::Path) -> String {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README", b"demo\n");
    write(&w, "sparse", b"/docs/\n");
    write(&w, "docs/guide.md", b"How to\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    url
}

#[test]
fn conf_git_13_partial_clones_work_and_sparse_oid_is_refused() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let url = seed(&s, &git, d.path());
    for (i, filter) in ["blob:none", "blob:limit=1", "tree:0"].iter().enumerate() {
        let dir = d.path().join(format!("c{i}"));
        git.ok(
            d.path(),
            &[
                "clone",
                "-q",
                "--no-checkout",
                &format!("--filter={filter}"),
                &url,
                dir.to_str().unwrap(),
            ],
        );
        assert_eq!(
            git.ok(&dir, &["config", "remote.origin.partialclonefilter"])
                .trim(),
            *filter
        );
    }
    let out = git
        .cmd(d.path())
        .args([
            "clone",
            "-q",
            "--no-checkout",
            "--filter=sparse:oid=main:sparse",
            &url,
            "sparse",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "a sparse:oid clone was served");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("sparse:oid"), "{err}");
}
