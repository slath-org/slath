// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jujutsu against a Slath remote, for every pinned jj version.
//!
//! jj binaries come from `$SLATH_TEST_JJ` (colon-separated paths) or from
//! `scripts/install-jj.sh`'s default location. Set `SLATH_SKIP_JJ_TESTS=1`
//! to skip. Besides the clone/push round trips, these tests record how jj
//! writes its change identity into Git commits, which Slath relies on.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use slath_git::commit::RawCommit;
use slath_tests::fixtures;
use slath_tests::server::{DEMO, GitClient, TestServer};
use slath_tests::sshd::{self, Sshd};

/// All jj binaries to test, with their versions.
pub(crate) fn jj_binaries() -> Vec<(String, PathBuf)> {
    if std::env::var_os("SLATH_SKIP_JJ_TESTS").is_some_and(|v| v == "1") {
        eprintln!("SLATH_SKIP_JJ_TESTS=1: skipping");
        return Vec::new();
    }
    let paths: Vec<PathBuf> = if let Some(list) = std::env::var_os("SLATH_TEST_JJ") {
        std::env::split_paths(&list).collect()
    } else {
        let dir = std::env::var_os("SLATH_TOOLS_DIR").map_or_else(
            || PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/slath/tools"),
            PathBuf::from,
        );
        let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("jj-"))
                    .map(|e| e.path().join("bin/jj"))
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        found
    };
    assert!(
        !paths.is_empty(),
        "no jj binaries found; run scripts/install-jj.sh <version> for each version in \
         tests/compat/versions.toml, set SLATH_TEST_JJ, or set SLATH_SKIP_JJ_TESTS=1"
    );
    paths
        .into_iter()
        .map(|p| {
            let out = Command::new(&p).arg("--version").output().unwrap();
            (String::from_utf8_lossy(&out.stdout).trim().to_owned(), p)
        })
        .collect()
}

/// One jj "machine": its own HOME and config.
pub(crate) struct Jj {
    bin: PathBuf,
    version: String,
    home: tempfile::TempDir,
    ssh_command: Option<String>,
}

impl Jj {
    pub(crate) fn new(version: &str, bin: &Path) -> Self {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("jj.toml"),
            "[user]\nname = \"Jay Jay\"\nemail = \"jj@example.org\"\n[ui]\npaginate = \"never\"\n",
        )
        .unwrap();
        Self {
            bin: bin.to_owned(),
            version: version.to_owned(),
            home,
            ssh_command: None,
        }
    }

    /// Adds settings to this machine's jj configuration.
    pub(crate) fn configure(&self, toml: &str) {
        let path = self.home.path().join("jj.toml");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(toml);
        std::fs::write(path, text).unwrap();
    }

    pub(crate) fn cmd(&self, cwd: &Path) -> Command {
        let mut c = Command::new(&self.bin);
        c.current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home.path())
            .env("JJ_CONFIG", self.home.path().join("jj.toml"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0");
        if let Some(ssh) = &self.ssh_command {
            c.env("GIT_SSH_COMMAND", ssh);
        }
        c
    }

    pub(crate) fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        self.cmd(cwd).args(args).output().unwrap()
    }

    pub(crate) fn ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.run(cwd, args);
        assert!(
            out.status.success(),
            "{} {args:?} failed:\n{}",
            self.version,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Runs `script` with `sh -c` as this machine, with `jj` on the PATH
    /// being this version: for commands Slath hands out as text.
    pub(crate) fn sh(&self, cwd: &Path, script: &str) -> String {
        let bin_dir = self.home.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let link = bin_dir.join("jj");
        if !link.exists() {
            std::os::unix::fs::symlink(&self.bin, &link).unwrap();
        }
        let mut path = std::ffi::OsString::from(&bin_dir);
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let out = Command::new("sh")
            .args(["-c", script])
            .current_dir(cwd)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.home.path())
            .env("JJ_CONFIG", self.home.path().join("jj.toml"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{} {script} failed:\n{}",
            self.version,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `jj log` of one revision with a template.
    pub(crate) fn show(&self, repo: &Path, rev: &str, template: &str) -> String {
        self.ok(repo, &["log", "--no-graph", "-r", rev, "-T", template])
            .trim()
            .to_owned()
    }
}

/// The Git object store of a jj repository: `.git` when colocated (the
/// default for `jj git init` in recent versions), else the internal store.
pub(crate) fn git_store(repo: &Path) -> PathBuf {
    let colocated = repo.join(".git");
    if colocated.is_dir() {
        colocated
    } else {
        repo.join(".jj/repo/store/git")
    }
}

/// The raw commit object `rev` resolves to in `git_dir`.
pub(crate) fn raw_commit(git: &GitClient, git_dir: &Path, rev: &str) -> RawCommit {
    let out = git
        .cmd(git_dir)
        .args(["cat-file", "commit", rev])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cat-file {rev}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    RawCommit::parse(out.stdout).unwrap()
}

/// Clone with jj, commit, push; then a second jj machine and a plain Git
/// clone both see the change, with the same change ID.
fn round_trip(server: &TestServer, url: &str, ssh: Option<String>) {
    let git = GitClient::new();
    for (version, bin) in jj_binaries() {
        let work = tempfile::tempdir().unwrap();
        let mut alice = Jj::new(&version, &bin);
        alice.ssh_command.clone_from(&ssh);
        alice.ok(work.path(), &["git", "clone", url, "a"]);
        let a = work.path().join("a");
        let msg = format!("Change from {version}");
        std::fs::write(a.join(format!("{}.txt", version.replace(' ', "_"))), &msg).unwrap();
        alice.ok(&a, &["describe", "-m", &msg]);
        alice.ok(&a, &["bookmark", "set", "main", "-r", "@"]);
        alice.ok(&a, &["git", "push", "--bookmark", "main"]);
        let change_id = alice.show(&a, "main", "change_id");
        let commit_id = alice.show(&a, "main", "commit_id");

        // The server has the commit, with jj's change-id header.
        let server_repo = server.repo_path(&DEMO);
        let c = raw_commit(&git, &server_repo, "refs/heads/main");
        assert_eq!(
            c.change_id(),
            Some(change_id.as_str()),
            "{version}: change-id header"
        );
        git.ok(&server_repo, &["fsck", "--strict", "--no-dangling"]);
        // Only the bookmark was pushed; no refs/jj/*.
        let refs = git.ok(&server_repo, &["for-each-ref", "--format=%(refname)"]);
        assert!(
            refs.lines().all(|r| r.starts_with("refs/heads/")),
            "{version}: {refs}"
        );

        // Second machine, jj: same commit and change ID.
        let mut bob = Jj::new(&version, &bin);
        bob.ssh_command.clone_from(&ssh);
        bob.ok(work.path(), &["git", "clone", url, "b"]);
        let b = work.path().join("b");
        assert_eq!(bob.show(&b, "main", "commit_id"), commit_id, "{version}");
        assert_eq!(bob.show(&b, "main", "change_id"), change_id, "{version}");
        assert_eq!(bob.show(&b, "main", "description"), msg, "{version}");

        // Second machine, plain Git.
        let mut clone = git.cmd(work.path());
        if let Some(ssh) = &ssh {
            clone.env("GIT_SSH_COMMAND", ssh);
        }
        let out = clone.args(["clone", "--quiet", url, "g"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let g = work.path().join("g");
        assert_eq!(
            git.ok(&g, &["rev-parse", "HEAD"]).trim(),
            commit_id,
            "{version}"
        );
        assert_eq!(
            raw_commit(&git, &g, "HEAD").change_id(),
            Some(change_id.as_str())
        );
    }
}

fn seeded_server(extra: &str) -> TestServer {
    let server = TestServer::start_full(&[DEMO], extra);
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    git.ok(&src, &["push", "--quiet", &server.url(&DEMO), "main"]);
    server
}

#[test]
fn conf_jj_01_clone_and_push_over_https() {
    if jj_binaries().is_empty() {
        return;
    }
    let server = seeded_server("");
    round_trip(&server, &server.url(&DEMO), None);
}

#[test]
fn conf_jj_01_clone_and_push_over_ssh() {
    if jj_binaries().is_empty() || sshd::skipped() {
        return;
    }
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = sshd::keygen(keys.path(), "jj");
    let server = seeded_server("");
    server.add_ssh_key("alice", &public);
    let sshd = Sshd::start(&server);
    round_trip(
        &server,
        &sshd.url("alice", "demo"),
        Some(sshd.git_ssh_command(&key)),
    );
}

/// How jj and Git treat the `change-id` header: present and `[k-z]{32}` by
/// default, absent with `git.write-change-id-header=false`, kept by
/// `git commit --amend`, dropped by `git rebase`.
#[test]
fn jj_change_id_header_behavior() {
    let git = GitClient::new();
    for (version, bin) in jj_binaries() {
        let work = tempfile::tempdir().unwrap();
        let jj = Jj::new(&version, &bin);
        jj.ok(work.path(), &["git", "init", "r"]);
        let r = work.path().join("r");
        let store = git_store(&r);
        std::fs::write(r.join("a"), "a").unwrap();
        jj.ok(&r, &["describe", "-m", "with header"]);
        let with = jj.show(&r, "@", "commit_id");
        let c = raw_commit(&git, &store, &with);
        let id = c
            .change_id()
            .unwrap_or_else(|| panic!("{version}: no valid change-id header"));
        assert_eq!(id, jj.show(&r, "@", "change_id"), "{version}");

        jj.ok(
            &r,
            &[
                "new",
                "-m",
                "without header",
                "--config",
                "git.write-change-id-header=false",
            ],
        );
        let without = jj.show(&r, "@", "commit_id");
        let c = raw_commit(&git, &store, &without);
        assert!(
            c.header(b"change-id").is_none(),
            "{version}: header written despite config"
        );

        // Plain Git rewriting a jj commit.
        let g = work.path().join("g");
        git.ok(work.path(), &["init", "--quiet", "g"]);
        git.ok(
            &g,
            &[
                "fetch",
                "--quiet",
                store.to_str().unwrap(),
                &format!("{with}:refs/heads/jj"),
            ],
        );
        git.ok(&g, &["checkout", "--quiet", "jj"]);
        git.ok(
            &g,
            &["commit", "--quiet", "--amend", "-m", "amended by git"],
        );
        assert_eq!(
            raw_commit(&git, &g, "HEAD").change_id(),
            Some(id),
            "{version}: amend"
        );
        git.ok(&g, &["commit", "--quiet", "--allow-empty", "-m", "child"]);
        git.ok(&g, &["rebase", "--quiet", "--force-rebase", "--root"]);
        assert_eq!(
            raw_commit(&git, &g, "HEAD~1").change_id(),
            None,
            "{version}: rebase"
        );
    }
}

/// jj conflict commits carry a `jj:trees` header and `.jjconflict-*` tree
/// entries, and `jj git push` refuses them.
#[test]
fn jj_conflicted_commits_are_marked_and_not_pushed() {
    let git = GitClient::new();
    let server = TestServer::start();
    for (version, bin) in jj_binaries() {
        let work = tempfile::tempdir().unwrap();
        let jj = Jj::new(&version, &bin);
        jj.ok(work.path(), &["git", "init", "r"]);
        let r = work.path().join("r");
        jj.ok(&r, &["describe", "-m", "x"]);
        std::fs::write(r.join("f"), "x\n").unwrap();
        let x = jj.show(&r, "@", "change_id");
        jj.ok(&r, &["new", "root()", "-m", "y"]);
        std::fs::write(r.join("f"), "y\n").unwrap();
        let y = jj.show(&r, "@", "change_id");
        jj.ok(&r, &["new", &x, &y, "-m", "conflicted merge"]);
        let commit = jj.show(&r, "@", "commit_id");
        let store = git_store(&r);
        assert!(
            raw_commit(&git, &store, &commit).has_jj_trees_header(),
            "{version}"
        );
        let tree = git.ok(&store, &["ls-tree", "--name-only", &commit]);
        assert!(
            tree.lines().any(|l| l.starts_with(".jjconflict-")),
            "{version}: {tree}"
        );

        jj.ok(&r, &["git", "remote", "add", "origin", &server.url(&DEMO)]);
        jj.ok(&r, &["bookmark", "create", "conflicted", "-r", "@"]);
        let out = jj.run(&r, &["git", "push", "--bookmark", "conflicted"]);
        assert!(
            !out.status.success(),
            "{version}: conflicted commit was pushed"
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("conflict"),
            "{version}"
        );
    }
}

/// Push protection (SEC-08) works for jj, which runs no client hooks: the
/// push is rejected with the finding and nothing reaches the server.
#[test]
fn conf_sec_08_jj_pushes_with_secrets_are_rejected() {
    let jjs = jj_binaries();
    if jjs.is_empty() {
        return;
    }
    let server = seeded_server("");
    let url = server.url(&DEMO);
    let git = GitClient::new();
    let (_, secret) = slath_core::secret_scan::samples()
        .into_iter()
        .find(|(r, _)| *r == "aws-access-key-id")
        .unwrap();
    for (version, bin) in jjs {
        let work = tempfile::tempdir().unwrap();
        let alice = Jj::new(&version, &bin);
        alice.ok(work.path(), &["git", "clone", &url, "a"]);
        let a = work.path().join("a");
        std::fs::write(a.join("credentials"), &secret).unwrap();
        alice.ok(&a, &["describe", "-m", "add credentials"]);
        alice.ok(&a, &["bookmark", "set", "main", "-r", "@"]);
        let commit_id = alice.show(&a, "main", "commit_id");
        let out = alice.run(&a, &["git", "push", "--bookmark", "main"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {err}");
        assert!(
            err.contains("(aws-access-key-id)") && err.contains("jj edit"),
            "{version}: {err}"
        );
        let repo = server.repo_path(&DEMO);
        let present = git
            .cmd(&repo)
            .args(["cat-file", "-e", &commit_id])
            .output()
            .unwrap();
        assert!(
            !present.status.success(),
            "{version}: the commit reached the server"
        );
    }
}

/// jj pushes tags (`--tag`, and `--all` with bookmarks): a writer creates
/// one, moving it needs the maintain role, and push protection scans what
/// a tag brings, as for Git.
#[test]
fn conf_jj_01_tag_pushes_meet_tag_rules_and_push_protection() {
    let jjs = jj_binaries();
    if jjs.is_empty() {
        return;
    }
    let server = seeded_server("");
    server.create_user("bob", slath_tests::server::PASSWORD, false);
    let r = server.client().api(
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/bob",
        Some(&server.token),
        Some(&serde_json::json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let mut web = server.login("bob", slath_tests::server::PASSWORD);
    let token = slath_tests::http::create_token(&mut web, "tags", &["repo:write"]);
    let url = format!("http://bob:{token}@{}/alice/demo.git", server.addr);
    let git = GitClient::new();
    let repo = server.repo_path(&DEMO);
    let (_, secret) = slath_core::secret_scan::samples()
        .into_iter()
        .find(|(r, _)| *r == "aws-access-key-id")
        .unwrap();
    for (version, bin) in jjs {
        let v = version.replace(['.', ' '], "_");
        let work = tempfile::tempdir().unwrap();
        let bob = Jj::new(&version, &bin);
        bob.ok(work.path(), &["git", "clone", &url, "b"]);
        let b = work.path().join("b");
        bob.ok(&b, &["new", "main@origin", "-m", "Tagged"]);
        std::fs::write(b.join(format!("tagged-{v}")), "t\n").unwrap();
        let tag = format!("t-{v}");
        bob.ok(&b, &["tag", "set", &tag, "-r", "@"]);
        // jj makes a tagged working-copy commit immutable and starts a new one.
        let tagged = bob.show(&b, &tag, "commit_id");
        bob.ok(&b, &["git", "push", "--tag", &tag]);
        let on_server = git.ok(&repo, &["rev-parse", &format!("refs/tags/{tag}")]);
        assert_eq!(on_server.trim(), tagged, "{version}: tag created");

        // Moving it needs the maintain role.
        bob.ok(
            &b,
            &["tag", "set", &tag, "-r", "main@origin", "--allow-move"],
        );
        let out = bob.run(&b, &["git", "push", "--tag", &tag]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: moved: {err}");
        assert!(err.contains("needs the maintain role"), "{version}: {err}");
        let on_server = git.ok(&repo, &["rev-parse", &format!("refs/tags/{tag}")]);
        assert_eq!(on_server.trim(), tagged, "{version}: tag kept");

        // A tag on a commit with a secret is refused; nothing arrives.
        bob.ok(&b, &["new", "main@origin", "-m", "Secret"]);
        std::fs::write(b.join("credentials"), &secret).unwrap();
        let secret_tag = format!("s-{v}");
        bob.ok(&b, &["tag", "set", &secret_tag, "-r", "@"]);
        let commit_id = bob.show(&b, &secret_tag, "commit_id");
        let out = bob.run(&b, &["git", "push", "--tag", &secret_tag]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {err}");
        assert!(err.contains("(aws-access-key-id)"), "{version}: {err}");
        let present = git
            .cmd(&repo)
            .args(["cat-file", "-e", &commit_id])
            .output()
            .unwrap();
        assert!(!present.status.success(), "{version}: the commit arrived");
    }
}
