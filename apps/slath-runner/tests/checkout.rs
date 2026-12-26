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
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_runner_lib::checkout::{Of, Request};
use slath_runner_lib::engine::Until;
use slath_runner_lib::git::Git;
use slath_runner_lib::place::Place;
use slath_runner_protocol::{Secret, Trust};
use slath_workflow::expr::{self, Object};
use tempfile::TempDir;

static GOES_ON: AtomicBool = AtomicBool::new(false);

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

fn git(directory: &Path, arguments: &[&str]) -> String {
    let mut command = Command::new("git");
    command.args(arguments).current_dir(directory).env_clear();
    command.env("PATH", std::env::var_os("PATH").unwrap());
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", directory);
    for who in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{who}_NAME"), "a");
        command.env(format!("GIT_{who}_EMAIL"), "a@example.org");
    }
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {arguments:?}: {said}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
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
        let mut helper = Command::new(env!("CARGO_BIN_EXE_slath-runner"))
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
}

#[test]
fn conf_ci_10_a_checkout_is_the_commit_of_the_run() {
    let w = World::new();
    let from = w.path("one");
    let odd = std::ffi::OsStr::from_bytes(b"od\xffd \n");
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
        (json!({"repository": "a/none"}), "Git couldn't do it: "),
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
