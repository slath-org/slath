// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The built-in checkout, with repositories on this machine in place of a
//! server.
#![allow(clippy::unwrap_used)]

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use slath_runner_lib::checkout::{Of, Request};
use slath_runner_lib::engine::Until;
use slath_runner_lib::git::Git;
use slath_runner_lib::place::Place;
use slath_runner_protocol::{Secret, Trust};
use slath_workflow::expr::{self, Object};
use tempfile::TempDir;

#[path = "common/built.rs"]
mod built;
#[path = "common/repository.rs"]
mod repository;

use repository::git;

static GOES_ON: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(true);

/// A server's repositories, and a runner.
struct World {
    directory: TempDir,
    helper: Child,
    place: Option<Place>,
    git: Git,
    token: Secret,
}

impl Drop for World {
    fn drop(&mut self) {
        self.place = None;
        let _ = self.helper.wait();
    }
}

impl World {
    /// `a/one` with two commits on `main`, and `a/other` with one on
    /// `trunk`.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for (name, branch) in [("one", "main"), ("other", "trunk")] {
            let (from, to) = (root.join(name), root.join(format!("server/a/{name}.git")));
            std::fs::create_dir_all(&from).unwrap();
            std::fs::create_dir_all(&to).unwrap();
            git(&to, &["init", "--bare", "-qb", branch]);
            git(&from, &["init", "-qb", branch]);
            git(&from, &["remote", "add", "origin", to.to_str().unwrap()]);
        }
        for name in ["work", "temp", "home"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        let mut helper = Command::new(built::runner_bin())
            .arg("inside")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (orders, answers) = (helper.stdin.take().unwrap(), helper.stdout.take().unwrap());
        let server = format!("file://{}", root.join("server").display());
        let world = Self {
            place: Some(Place::new(orders, answers, |_| {}).unwrap()),
            helper,
            git: Git {
                server,
                directory: root.join("git"),
                ca_file: None,
                keeps_copies: true,
            },
            token: Secret::new("the-token"),
            directory,
        };
        world.commit("one", "a", "first");
        world.commit("one", "a", "second");
        world.commit("other", "b", "of the other");
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    /// Commits a file, and pushes; returns the commit.
    fn commit(&self, repository: &str, file: &str, text: &str) -> String {
        let from = self.path(repository);
        std::fs::write(from.join(file), text).unwrap();
        self.push(repository)
    }

    fn push(&self, repository: &str) -> String {
        let from = self.path(repository);
        git(&from, &["add", "."]);
        git(&from, &["commit", "-qm", "change"]);
        git(&from, &["push", "-q", "origin", "HEAD"]);
        git(&from, &["rev-parse", "HEAD"])
    }

    /// The checkout of a run for a commit of `a/one`; its outputs, or why
    /// it failed.
    fn check_out(&self, commit: &str, full_ref: &str, with: Value) -> Result<Vec<String>, String> {
        self.check_out_as(Trust::Trusted, (commit, full_ref), with, &GOES_ON)
    }

    fn check_out_as(
        &self,
        trust: Trust,
        (commit, full_ref): (&str, &str),
        with: Value,
        cancelled: &AtomicBool,
    ) -> Result<Vec<String>, String> {
        let github = json!({
            "repository": "a/one", "repository_id": "17", "sha": commit, "ref": full_ref,
            "server_url": "https://git.example.org",
        });
        let github: expr::Value = serde_json::from_value(github).unwrap();
        let expr::Value::Object(github) = github else {
            panic!("not an object")
        };
        let github = Object::clone(&github);
        let with = with.as_object().unwrap().iter();
        let with = with.map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()));
        let request = Request::new(&with.collect(), &github)?;
        let of = Of {
            trust,
            token: &self.token,
            github: &github,
        };
        let until = Until {
            deadline: Instant::now() + Duration::from_secs(60),
            cancelled,
        };
        let work = self.path("work");
        let place = (self.place.as_ref().unwrap(), work.to_str().unwrap());
        let done = self.git.checkout(&request, of, place, until);
        let left = std::fs::read_dir(self.path("git/on-its-way")).unwrap();
        assert_eq!(left.count(), 0);
        let (outputs, line) = done.map_err(|e| e.to_string())?;
        assert!(!line.contains("the-token"));
        Ok(outputs.into_iter().map(|(_, value)| value).collect())
    }

    fn copies(&self, whose: &str) -> usize {
        let copies = std::fs::read_dir(self.path("git/copies").join(whose));
        let is_copy = |entry: std::io::Result<std::fs::DirEntry>| entry.unwrap().path().is_dir();
        copies.map_or(0, |all| all.map(is_copy).filter(|is| *is).count())
    }
}

#[test]
fn conf_ci_10_a_checkout_is_the_commit_of_the_run() {
    let w = World::new();
    let from = w.path("one");
    // Files on a Mac can't have names that aren't UTF-8.
    let odd: &[u8] = match cfg!(target_os = "macos") {
        true => b"od\xc3\xbfd \n",
        false => b"od\xffd \n",
    };
    let odd = std::ffi::OsStr::from_bytes(odd);
    std::fs::create_dir(from.join("b")).unwrap();
    std::fs::write(from.join("b").join(odd), "odd").unwrap();
    let large: Vec<u8> = (0..9_000_000_u32).map(|n| (n % 251) as u8).collect();
    std::fs::write(from.join("large"), &large).unwrap();
    std::fs::write(from.join("empty"), "").unwrap();
    std::fs::write(from.join("run"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(from.join("run"), PermissionsExt::from_mode(0o755)).unwrap();
    symlink("/etc", from.join("b/link")).unwrap();
    // It names a program that isn't set up, so none runs.
    std::fs::write(from.join(".gitattributes"), "a filter=x\n").unwrap();
    let commit = w.push("one");
    w.commit("one", "a", "newer than the run");
    std::fs::create_dir(w.path("work/from-before")).unwrap();
    symlink("/etc", w.path("work/link-from-before")).unwrap();

    let outputs = w.check_out(&commit, "refs/heads/main", json!({})).unwrap();
    assert_eq!(outputs, ["refs/heads/main", &commit]);
    let work = w.path("work");
    assert_eq!(std::fs::read_to_string(work.join("a")).unwrap(), "second");
    assert_eq!(std::fs::read(work.join("large")).unwrap(), large);
    assert_eq!(std::fs::read(work.join("empty")).unwrap(), b"");
    assert_eq!(std::fs::read(work.join("b").join(odd)).unwrap(), b"odd");
    assert_eq!(
        std::fs::read_link(work.join("b/link")).unwrap(),
        Path::new("/etc")
    );
    let mode = |name: &str| work.join(name).metadata().unwrap().permissions().mode() & 0o111;
    assert_eq!((mode("run"), mode("a")), (0o111, 0));
    assert!(!work.join("from-before").exists() && !work.join("link-from-before").exists());

    // Git in the job knows it as its own.
    assert_eq!(
        git(&work, &["status", "--porcelain", "--branch"]),
        "## main"
    );
    assert_eq!(git(&work, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(git(&work, &["rev-parse", "origin/main"]), commit);
    let origin = git(&work, &["remote", "get-url", "origin"]);
    assert_eq!(origin, "https://git.example.org/a/one.git");
    let config = std::fs::read_to_string(work.join(".git/config")).unwrap();
    assert!(!config.contains("Basic"), "{config}");
}

#[test]
fn conf_ci_10_a_checkout_has_the_files_as_git_writes_them() {
    let w = World::new();
    let from = w.path("one");
    let (work, expected) = (w.path("work"), w.path("expected"));
    let write = |path: &str, content: &str| {
        let path = from.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    for path in ["c-x", "c.x", "c/d.x", "c/d/e/f", "c/g/h", "z/$Id$"] {
        write(path, &format!("{path}\n$Id$\nü\n"));
    }
    // A submodule stays empty.
    std::fs::create_dir(from.join("c/other")).unwrap();
    let other = format!("160000,{},c/other", "1".repeat(40));
    git(&from, &["update-index", "--add", "--cacheinfo", &other]);

    let is_same = || {
        let commit = w.push("one");
        w.check_out(&commit, "refs/heads/main", json!({})).unwrap();
        assert_eq!(git(&work, &["status", "--porcelain"]), "");
        let server = w.path("server/a/one.git");
        let _ = std::fs::remove_dir_all(&expected);
        let to = expected.to_str().unwrap();
        git(&from, &["clone", "-q", server.to_str().unwrap(), to]);
        let mut diff = Command::new("diff");
        diff.args(["-r", "--no-dereference", "-x", ".git"]);
        let diff = diff.arg(&expected).arg(&work).output().unwrap();
        assert!(diff.status.success(), "{diff:?}");
    };
    let read = |path: &str| std::fs::read(work.join(path)).unwrap();
    is_same();
    assert!(work.join("c/other").is_dir());
    assert_eq!(read("c.x"), "c.x\n$Id$\nü\n".as_bytes());
    // Attributes that change nothing, and then some that do.
    write(".gitattributes", "* text=auto\n*.x eol=lf\n");
    is_same();
    assert_eq!(read("c.x"), "c.x\n$Id$\nü\n".as_bytes());
    write("c/.gitattributes", "d.x eol=crlf\nh ident\n");
    is_same();
    assert_eq!(read("c/d.x"), "c/d.x\r\n$Id$\r\nü\r\n".as_bytes());
    assert!(read("c/g/h").starts_with(b"c/g/h\n$Id: "));
    write("c/.gitattributes", "");
    write(".gitattributes", "c-x working-tree-encoding=latin1\n");
    std::fs::write(from.join("c-x"), b"\xfc\n").unwrap();
    is_same();
    assert_eq!(read("c-x"), b"\xfc\n");
    assert_eq!(git(&work, &["show", "HEAD:c-x"]), "ü");
}

#[test]
fn conf_ci_04_a_checkout_writes_nothing_beside_it() {
    let w = World::new();
    let from = w.path("one");
    let blob = git(&from, &["rev-parse", "HEAD:a"]);
    // As nobody makes them by accident: Git itself refuses such names.
    let tree = |mode: &str, kind: &str, id: &str, name: &str| {
        let input = w.path("tree");
        std::fs::write(&input, format!("{mode} {kind} {id}\t{name}\n")).unwrap();
        let mut command = Command::new("git");
        command.args(["mktree"]).current_dir(&from);
        let output = command.stdin(std::fs::File::open(input).unwrap());
        let output = output.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let inner = tree("100644", "blob", &blob, "config");
    for name in ["..", ".git", ".GIT"] {
        let outer = tree("040000", "tree", &inner, name);
        let commit = git(&from, &["commit-tree", "-m", "odd", &outer]);
        let to = format!("+{commit}:refs/heads/odd");
        git(&from, &["push", "-q", "origin", &to]);
        let error = w.check_out(&commit, "refs/heads/odd", json!({}));
        let error = error.unwrap_err();
        assert!(error.contains("invalid path"), "{name}: {error}");
        assert!(!w.path("config").exists());
        assert_eq!(std::fs::read_dir(w.path("work")).unwrap().count(), 0);
    }
}

#[test]
fn conf_ci_10_a_checkout_that_fails_disturbs_nothing_after_it() {
    let w = World::new();
    // More than goes to the helper at once, also when Git has packed it.
    let mut state = 1u64;
    let mut any = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state.to_be_bytes()
    };
    let large: Vec<u8> = (0..1_000_000).flat_map(|_| any()).collect();
    std::fs::write(w.path("one/large"), &large).unwrap();
    let commit = w.push("one");
    let main = "refs/heads/main";
    std::fs::write(w.path("work/file"), "").unwrap();
    let with = json!({"path": "file/in"});
    let error = w.check_out(&commit, main, with).unwrap_err();
    assert!(error.contains("work/file"), "{error}");
    let with = json!({"path": "beside"});
    w.check_out(&commit, main, with).unwrap();
    let copy = std::fs::read(w.path("work/beside/large")).unwrap();
    assert!(copy == large);
}

#[test]
fn conf_ci_10_a_checkout_takes_what_its_inputs_say() {
    let w = World::new();
    let from = w.path("one");
    let first = git(&from, &["rev-parse", "HEAD~1"]);
    git(&from, &["tag", "-am", "x", "v1", &first]);
    git(
        &from,
        &["push", "-q", "origin", "v1", "HEAD:refs/heads/v1/x"],
    );
    git(
        &from,
        &["push", "-q", "origin", "HEAD:refs/merge-requests/3/head"],
    );
    let head = git(&from, &["rev-parse", "HEAD"]);
    let work = w.path("work");
    let main = "refs/heads/main";

    // A run for a tag knows its message.
    let outputs = w.check_out(&first, "refs/tags/v1", json!({})).unwrap();
    assert_eq!(outputs, ["refs/tags/v1", &first]);
    assert_eq!(git(&work, &["describe"]), "v1");
    // One of a merge request.
    let name = "refs/merge-requests/3/head";
    w.check_out(&head, name, json!({})).unwrap();
    let remote = "refs/remotes/merge-requests/3/head";
    assert_eq!(git(&work, &["rev-parse", remote]), head);
    // By name, and with all that's there.
    let with = json!({"ref": "v1", "fetch-depth": "0", "path": "./sub/one/"});
    let outputs = w.check_out(&head, main, with).unwrap();
    assert_eq!(outputs, ["refs/tags/v1", &first]);
    let sub = work.join("sub/one");
    assert_eq!(std::fs::read_to_string(sub.join("a")).unwrap(), "first");
    assert_eq!(git(&sub, &["rev-list", "--count", "origin/main"]), "2");
    assert_eq!(git(&sub, &["rev-parse", "origin/v1/x"]), head);
    // Beside it, another repository, for later steps that push.
    let with = json!({"repository": "a/other", "path": "sub/other", "persist-credentials": "True"});
    w.check_out(&head, main, with).unwrap();
    let other = work.join("sub/other");
    assert_eq!(
        std::fs::read_to_string(other.join("b")).unwrap(),
        "of the other"
    );
    assert_eq!(git(&other, &["branch", "--show-current"]), "trunk");
    assert!(sub.join("a").exists());
    let key = "http.https://git.example.org/.extraheader";
    let header = "Authorization: Basic eC1hY2Nlc3MtdG9rZW46dGhlLXRva2Vu";
    assert_eq!(git(&other, &["config", key]), header);
    let outputs = w
        .check_out(&head, main, json!({"ref": first.to_uppercase()}))
        .unwrap();
    assert_eq!(outputs, [first.as_str(), &first]);

    std::fs::create_dir(w.path("server/a/empty.git")).unwrap();
    for (with, why) in [
        (json!({"ref": "none"}), "There's no branch or tag `none`."),
        (
            json!({"ref": "--upload-pack=x"}),
            "`ref` can't be `--upload-pack=x`.",
        ),
        (json!({"ref": "a:b"}), "`ref` can't be `a:b`."),
        (
            json!({"repository": "a/../b"}),
            "`repository` must be `namespace/name`, not `a/../b`.",
        ),
        (
            json!({"repository": "a/.."}),
            "`repository` must be `namespace/name`, not `a/..`.",
        ),
        (json!({"repository": "a/empty"}), "Git couldn't do it: "),
        (
            json!({"repository": "a/none"}),
            "A local run doesn't contact the server that has other repositories.",
        ),
        (json!({"path": "../x"}), "`path` must be in the workspace."),
        (json!({"path": "/x"}), "`path` must be in the workspace."),
        (
            json!({"fetch-depth": "all"}),
            "`fetch-depth` must be a number.",
        ),
        (
            json!({"persist-credentials": "yes"}),
            "`persist-credentials` must be `true` or `false`.",
        ),
    ] {
        let error = w.check_out(&head, main, with.clone()).unwrap_err();
        assert!(error.starts_with(why), "{with}: {error}");
    }
}

#[test]
fn conf_ci_04_copies_are_only_for_jobs_of_the_same_trust() {
    let w = World::new();
    let main = "refs/heads/main";
    let head = git(&w.path("one"), &["rev-parse", "HEAD"]);
    w.check_out(&head, main, json!({})).unwrap();
    assert_eq!((w.copies("trusted"), w.copies("external")), (1, 0));
    // From the copy alone: what's there isn't fetched again.
    let server = w.path("server/a/one.git");
    std::fs::rename(server.join("objects"), w.path("objects")).unwrap();
    std::fs::create_dir(server.join("objects")).unwrap();
    w.check_out(&head, main, json!({})).unwrap();
    let external = |cancelled| w.check_out_as(Trust::External, (&head, main), json!({}), cancelled);
    external(&GOES_ON).unwrap_err();
    std::fs::remove_dir(server.join("objects")).unwrap();
    std::fs::rename(w.path("objects"), server.join("objects")).unwrap();
    external(&GOES_ON).unwrap();
    assert_eq!((w.copies("trusted"), w.copies("external")), (1, 1));
    assert_eq!(external(&CANCELLED).unwrap_err(), "cancelled");
    // The server isn't asked whether a job may read a copy of another one.
    w.check_out(&head, main, json!({"repository": "a/other"}))
        .unwrap();
    assert_eq!(w.copies("trusted"), 1);

    // A broken copy only costs time.
    let copies = std::fs::read_dir(w.path("git/copies/trusted")).unwrap();
    let copy = copies
        .map(|copy| copy.unwrap().path())
        .find(|path| path.is_dir());
    let objects = copy.unwrap().join("objects");
    std::fs::remove_dir_all(&objects).unwrap();
    std::fs::create_dir(&objects).unwrap();
    w.check_out(&head, main, json!({})).unwrap();

    // Those that no job has used for long make room for a new one.
    let copies = std::fs::read_dir(w.path("git/copies/trusted")).unwrap();
    let old = SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    for entry in copies {
        let path = entry.unwrap().path();
        if path.extension().is_some() {
            let file = std::fs::File::options().write(true).open(path);
            file.unwrap().set_modified(old).unwrap();
        }
    }
    std::fs::remove_dir_all(w.path("git/copies/external")).unwrap();
    external(&GOES_ON).unwrap();
    assert_eq!((w.copies("trusted"), w.copies("external")), (0, 1));

    // Branches come and go.
    git(
        &w.path("one"),
        &["push", "-q", "origin", "HEAD:refs/heads/x"],
    );
    w.check_out(&head, "refs/heads/x", json!({"fetch-depth": "0"}))
        .unwrap();
    git(
        &w.path("one"),
        &["push", "-q", "origin", ":x", "HEAD:refs/heads/x/y"],
    );
    w.check_out(&head, "refs/heads/x/y", json!({"fetch-depth": "0"}))
        .unwrap();
}
