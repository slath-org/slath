// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Searching in the files of a commit: on its page, through the API, and as
//! an MCP tool.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::http::{create_repo, create_token, form_encode};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestRepo, TestServer};

use crate::facts::write;

const PROJECTS: &str = "[web]\nroot = \"apps/web\"\n";

/// `main` with two apps, a binary file, and one that's too large, and the
/// branch `other`.
fn seed(s: &TestServer, dir: &Path) -> GitClient {
    let git = GitClient::new();
    git.ok(dir, &["init", "-q", "-b", "main"]);
    write(dir, ".slath/projects.toml", PROJECTS.as_bytes());
    write(dir, "apps/web/a.ts", b"start();\nfunction stop(now) {}\n");
    write(dir, "apps/web/b.ts", "// \u{fc}ber stop(now)\n".as_bytes());
    write(dir, "apps/api/[id].go", b"func Stop(now) {}\n<b>stop</b>\n");
    write(dir, "logo.png", b"\0\x01stop(now)");
    write(dir, "large.txt", "stop(now)\n".repeat(1000).as_bytes());
    git.ok(dir, &["add", "-A"]);
    git.ok(dir, &["commit", "-q", "-m", "Start"]);
    git.ok(dir, &["switch", "-qc", "other"]);
    write(dir, "apps/web/c.ts", b"stop(now); // elsewhere\n");
    git.ok(dir, &["add", "-A"]);
    git.ok(dir, &["commit", "-q", "-m", "Other"]);
    git.ok(dir, &["push", "-q", &s.url(&DEMO), "main", "other"]);
    git
}

const CONFIG: &str = "[limits]\ncode_search_file_bytes = 5000\ncode_search_lines = 40\n";

fn found(answer: &Value) -> Vec<String> {
    let files = answer["files"].as_array().unwrap().iter();
    let of_file = |file: &Value| {
        let path = file["path"].as_str().unwrap().to_owned();
        let lines = file["lines"].as_array().unwrap().clone().into_iter();
        let one = |line: Value| format!("{}:{}", line["number"], line["text"].as_str().unwrap());
        lines
            .map(|line| format!("{path}:{}", one(line)))
            .collect::<Vec<_>>()
    };
    files.flat_map(of_file).collect()
}

struct Searching {
    s: TestServer,
    git: GitClient,
    dir: tempfile::TempDir,
    token: String,
}

impl Searching {
    fn start() -> Self {
        let s = TestServer::start_full(&[DEMO], CONFIG);
        let dir = tempfile::tempdir().unwrap();
        let git = seed(&s, dir.path());
        let token = create_token(&mut s.login("alice", PASSWORD), "t", &["repo:read"]);
        Self { s, git, dir, token }
    }

    fn get(&self, token: Option<&str>, query: &[(&str, &str)]) -> (u16, Value) {
        let query = form_encode(query);
        let path = format!("/api/v1/repos/alice/demo/search/code?{query}");
        let r = self.s.client().api("GET", &path, token, None);
        (r.status, r.json())
    }

    fn search(&self, query: &[(&str, &str)]) -> Value {
        let (status, answer) = self.get(Some(&self.token), query);
        assert_eq!(status, 200, "{answer}");
        answer
    }

    fn refusal(&self, query: &[(&str, &str)]) -> (u16, String) {
        let (status, answer) = self.get(Some(&self.token), query);
        (
            status,
            answer["errors"][0]["message"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    }

    fn mcp(&self, token: &str, arguments: &Value) -> Value {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                          "params": {"name": "search_code", "arguments": arguments}});
        let headers = [
            ("accept", "application/json, text/event-stream"),
            ("mcp-protocol-version", "2025-11-25"),
        ];
        let mut client = self.s.client();
        let r = client.api_with("POST", "/api/mcp", Some(token), Some(&call), &headers);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["result"].clone()
    }
}

#[test]
fn conf_git_14_the_api_finds_what_git_grep_finds() {
    let w = Searching::start();
    let main = w.git.ok(w.dir.path(), &["rev-parse", "main"]);
    let answer = w.search(&[("q", "stop(now)")]);
    let grep = [
        "grep",
        "-niIF",
        "stop(now)",
        "main",
        "--",
        ".",
        ":!large.txt",
    ];
    let grep = w.git.ok(w.dir.path(), &grep);
    let expected: Vec<&str> = grep
        .lines()
        .map(|l| l.strip_prefix("main:").unwrap())
        .collect();
    assert_eq!(expected.len(), 3);
    assert_eq!(found(&answer), expected);
    assert_eq!(answer["commit"], main.trim());
    assert_eq!(answer["stopped"], Value::Null);
    assert_eq!(
        (&answer["lines"], &answer["binary_files"]),
        (&json!(3), &json!(1))
    );
    assert_eq!(answer["too_large_files"], 1);
    // Characters, and nothing that goes without saying.
    let line = json!({"number": 1, "text": "// \u{fc}ber stop(now)", "column": 9});
    assert_eq!(answer["files"][2]["lines"][0], line);

    let lines = |query: &[(&str, &str)]| found(&w.search(query)).len();
    assert_eq!(lines(&[("q", "Stop(now)")]), 1, "smart case");
    assert_eq!(lines(&[("q", "Stop(now)"), ("case", "insensitive")]), 3);
    assert_eq!(lines(&[("q", "stop(now)"), ("case", "sensitive")]), 2);
    assert_eq!(lines(&[("q", r"st[oa]\w+\(\)"), ("regex", "true")]), 1);
    assert_eq!(lines(&[("q", "sta")]), 1);
    assert_eq!(lines(&[("q", "sta"), ("whole_words", "true")]), 0);
    let near = found(&w.search(&[
        ("q", "stop(now)"),
        ("path", "apps/web/a.ts"),
        ("context", "1"),
    ]));
    assert_eq!(near[0], "apps/web/a.ts:1:start();");

    // Elsewhere in the repository.
    assert_eq!(lines(&[("q", "stop(now)"), ("ref", "other")]), 4);
    assert_eq!(lines(&[("q", "elsewhere")]), 0);
    assert_eq!(lines(&[("q", "stop(now)"), ("path", "apps/web")]), 2);
    assert_eq!(lines(&[("q", "stop(now)"), ("project", "web")]), 2);
    assert_eq!(
        lines(&[("q", "stop(now)"), ("path", "apps/api/[id].go")]),
        1
    );

    // The same through MCP.
    let arguments = json!({"ns": "alice", "repo": "demo", "q": "stop(now)"});
    let told = w.mcp(&w.token, &arguments);
    let text = told["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), answer);
}

#[test]
fn conf_git_14_wrong_questions_are_explained() {
    let w = Searching::start();
    let is = |query: &[(&str, &str)], status: u16, words: &str| {
        let (got, message) = w.refusal(query);
        assert_eq!(got, status, "{query:?}: {message}");
        assert!(message.contains(words), "{query:?}: {message}");
    };
    is(&[("q", "")], 422, "Say what to look for.");
    is(&[("q", "a(b"), ("regex", "true")], 422, "unclosed group");
    is(
        &[("q", r"\w{1000}{1000}"), ("regex", "true")],
        422,
        "size limit",
    );
    is(&[("q", "a\nb")], 422, "within one line");
    is(&[("q", &"a".repeat(1001))], 422, "at most 1000 characters");
    is(
        &[("q", "a"), ("project", "nope")],
        422,
        "no project with this name",
    );
    is(&[("q", "a"), ("ref", "nope")], 404, "");
    is(&[("q", "a"), ("path", "nope")], 404, "");
    is(&[("q", "a"), ("path", "../x")], 404, "");
}

#[test]
fn conf_git_14_a_search_says_where_it_stopped() {
    let w = Searching::start();
    let limited = w.search(&[("q", "stop"), ("limit", "2")]);
    assert_eq!(limited["stopped"], "lines");
    assert_eq!(found(&limited).len(), 2);

    // An expression that takes some engines longer than the universe's age.
    write(w.dir.path(), "a.txt", "a".repeat(4000).as_bytes());
    let many = "x\n".repeat(500);
    for i in 0..3 {
        write(w.dir.path(), &format!("many-{i}.txt"), many.as_bytes());
    }
    w.git.ok(w.dir.path(), &["add", "-A"]);
    w.git.ok(w.dir.path(), &["commit", "-q", "-m", "Many"]);
    w.git
        .ok(w.dir.path(), &["push", "-q", &w.s.url(&DEMO), "HEAD:many"]);
    let started = std::time::Instant::now();
    let slow = w.search(&[
        ("q", "(a*)*b"),
        ("regex", "true"),
        ("path", "a.txt"),
        ("ref", "many"),
    ]);
    assert_eq!((found(&slow).len(), &slow["stopped"]), (0, &Value::Null));
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());

    // The server's limit stands above the client's, and each file shows its
    // first lines.
    let answer = w.search(&[
        ("q", "x"),
        ("whole_words", "true"),
        ("ref", "many"),
        ("limit", "9999"),
    ]);
    assert_eq!(
        (found(&answer).len(), &answer["stopped"]),
        (40, &json!("lines"))
    );
    assert_eq!(answer["files"][0]["more_lines"], 460);
}

#[test]
fn conf_git_14_an_unreadable_repository_is_missing_everywhere() {
    let w = Searching::start();
    w.s.create_user("mallory", PASSWORD, false);
    let mut mallory = w.s.login("mallory", PASSWORD);
    let token = create_token(&mut mallory, "t", &["repo:read"]);
    let query = [("q", "stop(now)")];
    let missing = |repo: &str| {
        let path = format!("/api/v1/repos/alice/{repo}/search/code?q=stop");
        let r = w.s.client().api("GET", &path, Some(&token), None);
        let mut problem = r.json();
        problem.as_object_mut().unwrap().remove("request_id");
        (r.status, problem)
    };
    assert_eq!(missing("demo").0, 404);
    assert_eq!(missing("demo"), missing("nothing"));
    assert_eq!(w.get(None, &query).0, 404);
    assert_eq!(mallory.get("/alice/demo/search/main?q=stop").status, 404);
    let mut visitor = w.s.client();
    let page = visitor.get("/alice/demo/search/main?q=stop");
    assert!(
        page.status != 200 && !page.body.contains("a.ts"),
        "{}",
        page.status
    );
    let arguments = json!({"ns": "alice", "repo": "demo", "q": "stop"});
    let told = w.mcp(&token, &arguments);
    assert_eq!(told["isError"], true, "{told}");
    assert!(!told.to_string().contains("a.ts"), "{told}");
    // A token without the scope can't either.
    let other = create_token(&mut w.s.login("alice", PASSWORD), "u", &["user:read"]);
    assert!(matches!(w.get(Some(&other), &query).0, 403 | 404));
}

#[test]
fn conf_git_14_the_page_searches_a_folder_without_scripts() {
    let w = Searching::start();
    let mut alice = w.s.login("alice", PASSWORD);
    let main = w.git.ok(w.dir.path(), &["rev-parse", "main"]);
    let main = main.trim();

    // The words go along from the page that finds names, and back.
    let names = alice.get("/alice/demo/find/main/apps?q=b%26c").body;
    assert!(
        names.contains(r#"href="/alice/demo/search/main/apps?q=b%26c""#),
        "{names}"
    );
    let empty = alice.get("/alice/demo/search/main/apps");
    assert_eq!(empty.status, 200);
    assert!(!empty.body.contains("No line"), "{}", empty.body);

    let page = alice.get("/alice/demo/search/main/apps?q=stop").body;
    assert!(page.contains("4 lines in 3 files"), "{page}");
    let link = format!(r#"href="/alice/demo/blob/{main}/apps/web/a.ts#L2""#);
    assert!(page.contains(&link), "{page}");
    assert!(
        page.contains("function <mark>stop</mark>(now) {}"),
        "{page}"
    );
    // What's in a file is never markup.
    assert!(
        page.contains("&#60;b&#62;<mark>stop</mark>&#60;/b&#62;"),
        "{page}"
    );
    assert!(
        page.contains(r#"href="/alice/demo/find/main/apps?q=stop""#),
        "{page}"
    );
    // Another branch gets the same question.
    let other = r#"href="/alice/demo/search/other/apps?q=stop&#38;words=1""#;
    let page = alice
        .get("/alice/demo/search/main/apps?q=stop&words=1")
        .body;
    assert!(
        page.contains(other) || page.contains(&other.replace("&#38;", "&amp;")),
        "{page}"
    );

    let nothing = alice.get("/alice/demo/search/main?q=nowhere%3Ci%3E").body;
    assert!(nothing.contains("nowhere&#60;i&#62;") || nothing.contains("nowhere&lt;i&gt;"));
    assert!(nothing.contains("1 file over 4 KiB left out"), "{nothing}");
    let wrong = alice.get("/alice/demo/search/main?q=a(b&regex=1");
    assert_eq!(wrong.status, 422);
    assert!(wrong.body.contains("unclosed group"), "{}", wrong.body);
    assert!(
        wrong.body.contains(r#"aria-invalid="true""#),
        "{}",
        wrong.body
    );
    assert_eq!(alice.get("/alice/demo/search/main/nope?q=a").status, 404);
}

/// Everybody can search a public repository, and nobody's question ends up
/// in a log.
#[test]
fn conf_git_14_visitors_search_public_repositories_and_no_question_is_logged() {
    let s = TestServer::start_full(&[DEMO], "[limits]\ncode_search_file_bytes = 5000\n");
    let mut alice = s.login("alice", PASSWORD);
    create_repo(&mut alice, "alice", "open", "public");
    let open = TestRepo {
        namespace: "alice",
        name: "open",
    };
    let dir = tempfile::tempdir().unwrap();
    let git = seed(&s, dir.path());
    git.ok(dir.path(), &["push", "-q", &s.url(&open), "main"]);
    let mut visitor = s.client();
    let page = visitor.get("/alice/open/search/main?q=function+stop");
    assert_eq!(page.status, 200);
    assert!(page.body.contains("1 line in 1 file"), "{}", page.body);
    let path = "/api/v1/repos/alice/open/search/code?q=secret-that-somebody-seeks";
    assert_eq!(visitor.api("GET", path, None, None).status, 200);
    let log = s.log();
    assert!(!log.contains("secret-that-somebody-seeks"), "{log}");
    assert!(!log.contains("function+stop"), "{log}");
}
