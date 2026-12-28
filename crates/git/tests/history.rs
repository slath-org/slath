// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The history and the files of a path. Needs a system Git at `/usr/bin/git` (or
//! `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::Command;

use slath_git::args::RepoPath;
use slath_git::browse::{dir_files, log};
use slath_git::{ObjectId, Runner, RunnerConfig};

fn git_bin() -> PathBuf {
    std::env::var_os("SLATH_TEST_GIT").map_or_else(|| "/usr/bin/git".into(), PathBuf::from)
}

/// Names such as `[id].tsx` are common in web projects, and are patterns to
/// Git unless one says otherwise.
#[tokio::test]
async fn the_history_of_a_path_takes_it_literally() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let runner = Runner::new(RunnerConfig::new(git_bin(), home)).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new(git_bin())
            .current_dir(dir.path())
            .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {error}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::create_dir(dir.path().join("pages")).unwrap();
    let files = ["pages/[id].tsx", "pages/d.tsx", "pages/*", ":(top)x"];
    for file in files {
        std::fs::write(dir.path().join(file), file).unwrap();
        git(&["add", "-A", "--", ".", ":!home"]);
        git(&["commit", "-q", "-m", file]);
    }
    let head = ObjectId::parse(git(&["rev-parse", "HEAD"]).as_bytes()).unwrap();
    let git_dir = dir.path().join(".git");
    for file in files {
        let path = RepoPath::parse(file).unwrap();
        let entries = log(&runner, &git_dir, &head, &path, 0, 10).await.unwrap();
        let subjects: Vec<_> = entries.iter().map(|e| e.subject.as_str()).collect();
        assert_eq!(subjects, [file]);
    }
    let pages = RepoPath::parse("pages").unwrap();
    let entries = log(&runner, &git_dir, &head, &pages, 0, 10).await.unwrap();
    assert_eq!(entries.len(), 3);

    std::fs::create_dir(dir.path().join("--")).unwrap();
    std::fs::write(dir.path().join("--/x"), "x").unwrap();
    git(&["add", "-A", "--", ".", ":!home"]);
    git(&["commit", "-q", "-m", "dashes"]);
    let head = ObjectId::parse(git(&["rev-parse", "HEAD"]).as_bytes()).unwrap();
    let listed = dir_files(&runner, &git_dir, &head, &pages, 10).await;
    let files: [&[u8]; 3] = [b"pages/*", b"pages/[id].tsx", b"pages/d.tsx"];
    assert_eq!(listed.unwrap().0, files);
}
