// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Function context in diffs (DIFF-03): hunk headers name the enclosing
//! function by Git's built-in drivers, for the languages the instance
//! maps and as the default branch's `.gitattributes` says; a merge
//! request's own attributes change nothing until merged, and no attribute
//! makes Git run a command. Git-made and jj-made commits read the same.

use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::write;
use crate::jj::{Jj, jj_binaries};

/// The hunk headers of a commit's diff, as the API serves it.
fn headers(s: &TestServer, commit: &str) -> Vec<String> {
    let r = s.client().api(
        "GET",
        &format!("/api/v1/repos/alice/demo/commits/{commit}/diff"),
        Some(&s.token),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
        .lines()
        .filter(|l| l.starts_with("@@ "))
        .map(str::to_owned)
        .collect()
}

/// A body of `n` lines that no heuristic takes for a definition.
fn filler(n: usize, indent: &str) -> String {
    (0..n).map(|i| format!("{indent}x{i} = {i};\n")).collect()
}

/// Files whose last line, deep in a function, changes: path, the text
/// before and after the change, and the function the header must name.
fn fixtures() -> Vec<(&'static str, String, &'static str)> {
    let body = filler(12, "    ");
    vec![
        (
            "src/lib.rs",
            format!("impl Parser {{\n    pub fn parse_args(&self) {{\n{body}"),
            "pub fn parse_args(&self) {",
        ),
        // An indented method: the default heuristic would name the class.
        (
            "app/models.py",
            format!(
                "class Model:\n    def save(self):\n{}",
                filler(12, "        ")
            ),
            "def save(self):",
        ),
        (
            "cmd/main.go",
            format!("package main\n\nfunc run() {{\n{body}"),
            "func run() {",
        ),
        (
            "src/App.java",
            format!("class App {{\n    public void start() {{\n{body}"),
            "public void start() {",
        ),
        (
            "lib/util.cc",
            format!("namespace n {{\nint count(int a) {{\n{body}"),
            "int count(int a) {",
        ),
        (
            "lib/tool.rb",
            format!("module Tool\n  def self.go\n{}", filler(12, "    ")),
            "def self.go",
        ),
        (
            "src/Main.kt",
            format!("class Main {{\n    fun launch() {{\n{body}"),
            "fun launch() {",
        ),
    ]
}

/// Pushes `files` as a first commit, then the same with a changed last
/// line as a second; the second's ID.
fn push_change(
    git: &GitClient,
    w: &std::path::Path,
    url: &str,
    branch: &str,
    files: &[(&str, String)],
) -> String {
    for (p, text) in files {
        write(w, p, text.as_bytes());
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "before"]);
    for (p, text) in files {
        write(w, p, format!("{text}    changed = 1;\n").as_bytes());
    }
    git.ok(w, &["commit", "-qam", "after"]);
    git.ok(
        w,
        &["push", "-q", url, &format!("HEAD:refs/heads/{branch}")],
    );
    git.ok(w, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn init(git: &GitClient, d: &std::path::Path) -> std::path::PathBuf {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    git.ok(&w, &["init", "-q", "-b", "main"]);
    w
}

#[test]
fn conf_diff_03_hunk_headers_name_the_function_in_each_mapped_language() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = init(&git, d.path());
    let files: Vec<(&str, String)> = fixtures().into_iter().map(|(p, t, _)| (p, t)).collect();
    let head = push_change(&git, &w, &s.url(&DEMO), "main", &files);
    let got = headers(&s, &head);
    assert_eq!(got.len(), files.len(), "{got:?}");
    for (path, _, want) in fixtures() {
        assert!(
            got.iter().any(|h| h.ends_with(want)),
            "{path}: no header naming {want:?} in {got:?}"
        );
    }
}

#[test]
fn conf_diff_03_attributes_count_only_from_the_default_branch_and_run_nothing() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = init(&git, d.path());
    let url = s.url(&DEMO);
    let text = format!(
        "class Model:\n    def save(self):\n{}",
        filler(12, "        ")
    );
    write(&w, "README", b"demo\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);

    // A branch whose own .gitattributes would map `.model` to Python, and
    // names drivers that would convert or run something if defined.
    git.ok(&w, &["switch", "-q", "-c", "topic"]);
    write(
        &w,
        ".gitattributes",
        b"*.model diff=python\n*.conv diff=conv\n*.evil diff=evil\n",
    );
    let topic = push_change(
        &git,
        &w,
        &url,
        "topic",
        &[
            ("m.model", text.clone()),
            ("a.conv", text.clone()),
            ("a.evil", text.clone()),
        ],
    );
    let got = headers(&s, &topic);
    assert_eq!(got.len(), 3, "{got:?}");
    // The default heuristic: the class, not the method.
    for h in &got {
        assert!(h.ends_with("@@ class Model:"), "{got:?}");
    }
    let diff = s
        .client()
        .api(
            "GET",
            &format!("/api/v1/repos/alice/demo/commits/{topic}/diff"),
            Some(&s.token),
            None,
        )
        .body;
    // Shown as text: nothing converted the files.
    assert_eq!(diff.matches("+    changed = 1;").count(), 3, "{diff}");

    // Once the attributes are on the default branch, they count.
    git.ok(&w, &["push", "-q", &url, "topic:main"]);
    let got = headers(&s, &topic);
    let model = got
        .iter()
        .filter(|h| h.ends_with("def save(self):"))
        .count();
    assert_eq!(model, 1, "{got:?}");
    assert_eq!(
        got.iter()
            .filter(|h| h.ends_with("@@ class Model:"))
            .count(),
        2,
        "undefined drivers keep the default: {got:?}"
    );
}

#[test]
fn conf_diff_03_git_and_jj_commits_get_the_same_headers() {
    for (version, bin) in jj_binaries() {
        let s = TestServer::start();
        let git = GitClient::new();
        let d = tempfile::tempdir().unwrap();
        let w = init(&git, d.path());
        let url = s.url(&DEMO);
        let files: Vec<(&str, String)> = fixtures().into_iter().map(|(p, t, _)| (p, t)).collect();
        let by_git = push_change(&git, &w, &url, "main", &files);

        let jj = Jj::new(&version, &bin);
        let j = d.path().join("jj");
        jj.ok(d.path(), &["git", "clone", &url, j.to_str().unwrap()]);
        jj.ok(&j, &["new", "main-"]);
        for (p, text) in &files {
            std::fs::write(j.join(p), format!("{text}    changed = 1;\n")).unwrap();
        }
        jj.ok(&j, &["commit", "-m", "after, by jj"]);
        jj.ok(&j, &["bookmark", "create", "by-jj", "-r", "@-"]);
        jj.ok(&j, &["git", "push", "--bookmark", "by-jj"]);
        let by_jj = jj.show(&j, "@-", "commit_id");
        assert_eq!(headers(&s, &by_git), headers(&s, &by_jj), "{version}");
    }
}
