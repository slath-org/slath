// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What later changes do to one that has landed. Needs a system Git at
//! `/usr/bin/git` (or `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use slath_git::aftermath::{changes_lines_of, patch_digest, steps, undoes};
use slath_git::args::RepoPath;
use slath_git::browse::blame;
use slath_git::{ObjectId, Runner, RunnerConfig};

const MAX: usize = 1 << 20;

fn git_bin() -> PathBuf {
    std::env::var_os("SLATH_TEST_GIT").map_or_else(|| "/usr/bin/git".into(), PathBuf::from)
}

struct Repo {
    dir: tempfile::TempDir,
    path: PathBuf,
    runner: Runner,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut cfg = RunnerConfig::new(git_bin(), home);
        cfg.read_timeout = Duration::from_secs(20);
        let runner = Runner::new(cfg).unwrap();
        let repo = Self {
            path: dir.path().join(".git"),
            dir,
            runner,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new(git_bin())
            .current_dir(self.dir.path())
            .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {error}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn head(&self) -> ObjectId {
        ObjectId::parse(self.git(&["rev-parse", "HEAD"]).as_bytes()).unwrap()
    }

    /// Commits a file with these lines.
    fn write(&self, file: &str, lines: &[&str]) -> ObjectId {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(self.dir.path().join(file), text).unwrap();
        self.git(&["add", "-A", "--", file]);
        self.git(&["commit", "-q", "-m", "change"]);
        self.head()
    }

    async fn digest(&self, from: &ObjectId, to: &ObjectId) -> Option<[u8; 32]> {
        let found = patch_digest(&self.runner, &self.path, (from, to), MAX);
        found.await.unwrap()
    }

    async fn touched(&self, from: &ObjectId, to: &ObjectId, since: &ObjectId) -> Vec<ObjectId> {
        let found = changes_lines_of(&self.runner, &self.path, (from, to), since, (MAX, 9));
        found.await.unwrap().unwrap().into_iter().collect()
    }
}

#[tokio::test]
async fn only_an_exact_revert_undoes_a_change() {
    let r = Repo::new();
    let old = r.write("a", &["1", "2", "3", "4", "5", "6", "7"]);
    let new = r.write("a", &["1", "2", "3", "four", "5", "6", "7", "8"]);
    // The lines beside it change, and others move it.
    let before = r.write("a", &["0", "1", "2", "three", "four", "5", "6", "7", "8"]);
    r.git(&["mv", "a", "b c"]);
    r.git(&["mv", "b c", "a"]);
    let undone = r.write("a", &["0", "1", "2", "three", "4", "5", "6", "7"]);
    let is_undone =
        async |to: &ObjectId| undoes(&r.runner, &r.path, (&old, &new), (&before, to)).await;
    // Neighbouring lines that changed are a conflict, so it isn't exact.
    assert!(!is_undone(&undone).await.unwrap());
    assert_eq!(r.digest(&new, &old).await, r.digest(&before, &undone).await);

    r.git(&["reset", "-q", "--hard", new.as_str()]);
    let before = r.write("a", &["0", "1", "2", "3", "four", "5", "6", "7", "8"]);
    let undone = r.write("a", &["0", "1", "2", "3", "4", "5", "6", "7"]);
    let is_undone =
        async |to: &ObjectId| undoes(&r.runner, &r.path, (&old, &new), (&before, to)).await;
    assert!(is_undone(&undone).await.unwrap());
    assert_eq!(r.digest(&new, &old).await, r.digest(&before, &undone).await);
    // Only a part of it, or more than it.
    r.git(&["reset", "-q", "--hard", before.as_str()]);
    let part = r.write("a", &["0", "1", "2", "3", "4", "5", "6", "7", "8"]);
    assert!(!is_undone(&part).await.unwrap());
    assert_ne!(r.digest(&new, &old).await, r.digest(&before, &part).await);
    let more = r.write("a", &["1", "2", "3", "4", "5", "6", "7"]);
    assert!(!is_undone(&more).await.unwrap());
    // What changes nothing undoes nothing.
    assert!(!is_undone(&before).await.unwrap());
    let nothing = undoes(&r.runner, &r.path, (&old, &old), (&new, &new));
    assert!(!nothing.await.unwrap());
    let short = patch_digest(&r.runner, &r.path, (&old, &new), 10);
    assert_eq!(short.await.unwrap(), None);
}

#[tokio::test]
async fn the_steps_of_a_branch_are_its_own_line() {
    let r = Repo::new();
    let base = r.write("a", &["1"]);
    r.git(&["switch", "-q", "-c", "side"]);
    r.write("b", &["1"]);
    r.write("b", &["2"]);
    r.git(&["switch", "-q", "main"]);
    let own = r.write("a", &["2"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let merge = r.head();
    let found = async |since: &ObjectId, max| {
        let found = steps(&r.runner, &r.path, since, &merge, max).await;
        found.unwrap()
    };
    let all = vec![(own.clone(), merge.clone()), (base.clone(), own.clone())];
    assert_eq!(found(&base, 2).await, Some(all));
    assert_eq!(found(&base, 1).await, None);
    assert_eq!(found(&merge, 5).await, Some(Vec::new()));
    // A commit of the side isn't on the line.
    let side = ObjectId::parse(r.git(&["rev-parse", "side"]).as_bytes()).unwrap();
    assert_eq!(found(&side, 5).await, Some(Vec::new()));
}

#[tokio::test]
async fn changed_lines_lead_to_what_brought_them() {
    let r = Repo::new();
    let file = "with \"quotes\" ü";
    let base = r.write(file, &["1", "2", "3", "4"]);
    r.git(&["switch", "-q", "-c", "side"]);
    r.write(file, &["1", "2", "3", "4", "side"]);
    r.git(&["switch", "-q", "main"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let merge = r.head();
    let two = r.write(file, &["1", "two", "3", "4", "side"]);
    // A line from before, one of the merge, and a new line.
    let first = r.write(file, &["one", "two", "3", "4", "side"]);
    assert_eq!(r.touched(&two, &first, &base).await, []);
    let last = r.write(file, &["one", "two", "3", "4", "other", "new"]);
    assert_eq!(r.touched(&first, &last, &base).await, [merge]);
    // What only adds lines changes none.
    let more = r.write(file, &["one", "two", "x", "3", "4", "other", "new"]);
    assert_eq!(r.touched(&last, &more, &base).await, []);
    r.git(&["rm", "-q", file]);
    r.git(&["commit", "-q", "-m", "delete"]);
    let mut all = r.touched(&more, &r.head(), &base).await;
    let mut expected = vec![two, first, last, more];
    all.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    expected.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(all, expected);
}

/// Git 2.98 skips the commits that `.git-blame-ignore-revs` lists, in a bare
/// repository as in a checkout.
#[tokio::test]
async fn no_file_in_the_repository_hides_a_change() {
    let r = Repo::new();
    let base = r.write("a", &["1", "2"]);
    let landed = r.write("a", &["1 ", "2"]);
    let fixed = r.write("a", &["1", "2"]);
    let head = r.write(".git-blame-ignore-revs", &[landed.as_str(), fixed.as_str()]);
    r.git(&["config", "core.bare", "true"]);
    assert_eq!(r.touched(&landed, &fixed, &base).await, [landed]);
    let path = RepoPath::parse("a").unwrap();
    let found = blame(&r.runner, &r.path, &head, &path).await.unwrap();
    let commits: Vec<_> = found.lines.iter().map(|l| &l.commit).collect();
    assert_eq!(commits, [&fixed, &base]);
}

#[tokio::test]
async fn submodules_and_links_are_no_obstacle() {
    let r = Repo::new();
    let base = r.write("a", &["1"]);
    let point = |to: &ObjectId, link: &str| {
        let submodule = format!("160000,{},sub", to.as_str());
        r.git(&["update-index", "--add", "--cacheinfo", &submodule]);
        let path = r.dir.path().join("link");
        let _ = std::fs::remove_file(&path);
        std::os::unix::fs::symlink(link, path).unwrap();
        r.git(&["add", "link"]);
        r.git(&["commit", "-q", "-m", "point elsewhere"]);
        r.head()
    };
    let first = point(&base, "one");
    let second = point(&first, "two");
    // The link has a line, which another commit brought.
    let touched = r.touched(&first, &second, &base).await;
    assert_eq!(touched, std::slice::from_ref(&first));
    let third = point(&base, "one");
    let undone = undoes(&r.runner, &r.path, (&first, &second), (&second, &third));
    assert!(undone.await.unwrap());
    assert_eq!(
        r.digest(&second, &first).await,
        r.digest(&second, &third).await
    );
    assert_ne!(
        r.digest(&first, &second).await,
        r.digest(&base, &second).await
    );
}
