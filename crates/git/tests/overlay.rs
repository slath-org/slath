// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Some files of one commit on top of another. Needs a system Git at
//! `/usr/bin/git` (or `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use slath_git::browse::changed_files;
use slath_git::overlay::with_files;
use slath_git::{ObjectId, Runner, RunnerConfig};

struct Repository {
    dir: tempfile::TempDir,
    runner: Runner,
}

impl Repository {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let git = std::env::var_os("SLATH_TEST_GIT");
        let git = git.map_or_else(|| PathBuf::from("/usr/bin/git"), PathBuf::from);
        let runner = Runner::new(RunnerConfig::new(git, home)).unwrap();
        std::fs::create_dir(dir.path().join("w")).unwrap();
        let new = Self { dir, runner };
        new.git(&["init", "-q", "-b", "main"]);
        new
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join("w").join(path)
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new(&self.runner.config().git_bin)
            .current_dir(self.at(""))
            .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
            .args(args)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {errors}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.at(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self) -> ObjectId {
        self.git(&["add", "--all"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
        ObjectId::parse(self.git(&["rev-parse", "HEAD"])).unwrap()
    }

    /// The files of `base` with those of `head` that `wanted` accepts.
    async fn overlay(&self, base: &ObjectId, head: &ObjectId, wanted: fn(&str) -> bool) -> String {
        let git_dir = self.at(".git");
        let mut files = changed_files(&self.runner, &git_dir, Some(base), head)
            .await
            .unwrap();
        files.retain(|file| wanted(std::str::from_utf8(&file.path).unwrap()));
        let index = self.dir.path().join("index");
        let tree = with_files(&self.runner, &git_dir, base, &files, &index);
        let tree = tree.await.unwrap();
        assert!(!Path::new(&index).exists());
        self.git(&[
            "ls-tree",
            "-r",
            "--format=%(objectmode) %(path)",
            tree.as_str(),
        ])
    }
}

fn is_test(path: &str) -> bool {
    path.starts_with("tests")
}

#[tokio::test]
async fn conf_ci_14_the_tests_of_a_change_come_without_the_change() {
    let repo = Repository::new();
    for path in [
        "src/a",
        "src/deep/b",
        "tests/gone",
        "tests/kept",
        "tests/old",
    ] {
        repo.write(path, &format!("what is in {path}\n").repeat(9));
    }
    let base = repo.commit();
    repo.write("src/a", "the change\n");
    repo.write("tests/kept", "changed\n");
    repo.write("tests/new/deep", "new\n");
    std::fs::remove_file(repo.at("tests/gone")).unwrap();
    std::fs::rename(repo.at("tests/old"), repo.at("tests/moved")).unwrap();
    std::os::unix::fs::symlink("kept", repo.at("tests/link")).unwrap();
    let head = repo.commit();
    let before = repo.git(&["status", "--porcelain"]);

    let files = repo.overlay(&base, &head, is_test).await;
    let expected = "100644 src/a\n100644 src/deep/b\n100644 tests/gone\n100644 tests/kept\n\
                    120000 tests/link\n100644 tests/moved\n100644 tests/new/deep";
    assert_eq!(files, expected);
    // The repository's own index isn't touched.
    assert_eq!(repo.git(&["status", "--porcelain"]), before);

    // Without tests, it's the base itself; with everything, the head.
    let same = repo.overlay(&base, &head, |_| false).await;
    assert!(
        same.ends_with("tests/gone\n100644 tests/kept\n100644 tests/old"),
        "{same}"
    );
}

#[tokio::test]
async fn conf_ci_14_a_file_and_a_directory_can_change_places() {
    let repo = Repository::new();
    repo.write("tests", "all tests in one file, which moves\n");
    repo.write("spec/a", "a\n");
    let base = repo.commit();
    std::fs::remove_file(repo.at("tests")).unwrap();
    repo.write("tests/all", "all tests in one file, which moves\n");
    std::fs::remove_dir_all(repo.at("spec")).unwrap();
    repo.write("spec", "one file\n");
    let head = repo.commit();
    let files = repo.overlay(&base, &head, |_| true).await;
    assert_eq!(files, "100644 spec\n100644 tests/all");
}
