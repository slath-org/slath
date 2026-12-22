// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What one person stores can't make pages expensive for everyone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use slath_tests::http::csrf_token;
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

/// The most text a comment or description takes (`limits.text_max_bytes`).
const TEXT: usize = 256 * 1024;
/// Unoptimized test builds take about ten times as long as a release.
const RENDERS_WITHIN: Duration = Duration::from_secs(10);
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);

fn server() -> TestServer {
    server_with("")
}

fn server_with(config: &str) -> TestServer {
    // Two threads serve requests, so two documents that rendered on them
    // would hold everyone up.
    TestServer::start_opts(&[DEMO], config, &[("TOKIO_WORKER_THREADS", "2")])
}

/// `piece` as often as it fits into `len` bytes.
fn fill(piece: &str, len: usize) -> String {
    piece.repeat(len / piece.len())
}

/// `open` as often as it fits together with as many `close`, around a word.
fn nest(open: &str, close: &str, len: usize) -> String {
    let n = len / (open.len() + close.len()) - 1;
    format!("{}x{}", open.repeat(n), close.repeat(n))
}

fn numbered(len: usize, line: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    for i in 0.. {
        let l = line(i);
        if out.len() + l.len() > len {
            break;
        }
        out.push_str(&l);
    }
    out
}

/// Markdown that is known to be slow in one renderer or another.
fn markdown(len: usize) -> Vec<(&'static str, String)> {
    let table = |cols: usize, row: &str| {
        let head = format!("{}|\n{}|\n", "|a".repeat(cols), "|-".repeat(cols));
        let rows = fill(row, len - head.len());
        head + &rows
    };
    vec![
        ("quotes", fill(">", len)),
        ("quotes with spaces", fill("> ", len)),
        (
            "quotes, deeper by line",
            numbered(len, |i| format!("{} a\n\n", ">".repeat(i))),
        ),
        (
            "many deep quotes",
            numbered(len, |_| format!("{} a\n\n", ">".repeat(500))),
        ),
        ("quotes and lists", fill("> - ", len)),
        ("quotes and numbers", fill("> 1. ", len)),
        ("lists", fill("- ", len)),
        ("numbers", fill("1. ", len)),
        (
            "lists, deeper by line",
            numbered(len, |i| format!("{}- a\n", " ".repeat(i))),
        ),
        ("alerts", fill("> [!NOTE]\n> ", len)),
        ("emphasis", nest("*a **b ", " b** a*", len)),
        ("emphasis of two kinds", nest("*a _b ", " b_ a*", len)),
        ("strong", nest("**a ", " a**", len)),
        ("struck", nest("~~a *b ", " b* a~~", len)),
        ("open emphasis", fill("*a **b _c ", len)),
        ("images", nest("![a ", "](b)", len)),
        ("links", nest("[a ", "](b)", len)),
        ("brackets", fill("[", len)),
        ("closed brackets", nest("[", "]", len)),
        (
            "backticks",
            numbered(len, |i| format!("{} ", "`".repeat(i + 1))),
        ),
        (
            "footnotes",
            numbered(len, |i| format!("a[^{i}]\n\n[^{i}]: x\n\n")),
        ),
        ("one footnote", fill("[^a] ", len - 20) + "\n\n[^a]: x"),
        (
            "footnotes in footnotes",
            numbered(len, |i| format!("[^{i}]: [^{}]\n\n", i + 1)),
        ),
        (
            "references",
            format!("{}\n\n[a]: /{}", fill("[a] ", len / 2), fill("u", len / 3)),
        ),
        ("definitions", numbered(len, |i| format!("[{i}]: /a\n"))),
        ("wide table", table(len / 8, "|b")),
        ("table of short rows", table(5000, "|b\n")),
        ("table of narrow rows", table(100, "|b\n")),
        ("addresses", fill("http://a.b ", len)),
        ("mail addresses", fill("a@b.c ", len)),
        (
            "address in brackets",
            format!("http://a.b/{}", fill("(", len - 20)),
        ),
        (
            "address with entities",
            format!("http://a.b/{}", fill("&amp;", len - 20)),
        ),
        ("tags", fill("<a ", len)),
        ("comments", fill("<!-- ", len)),
        ("processing instructions", fill("<?", len)),
        ("character data", fill("<![CDATA[", len)),
        ("entities", fill("&#1;", len)),
        ("headings", fill("# a\n", len)),
        ("underlined headings", fill("a\n=\n", len)),
        ("tasks", fill("- [ ] a\n", len)),
        ("code", fill("```rust\nfn\n```\n", len)),
        ("backslashes", fill("\\", len)),
        ("mentions", fill("@a ", len)),
        ("references to items", fill("a/b#1 ", len)),
    ]
}

/// Runs `work` while another client keeps asking for the version, and says
/// how long the slowest answer took.
fn slowest_answer(s: &TestServer, work: impl FnOnce()) -> Duration {
    let done = AtomicBool::new(false);
    std::thread::scope(|t| {
        let asking = t.spawn(|| {
            let mut c = s.client();
            let mut slowest = Duration::ZERO;
            // Slower than the rate limit for one client.
            while !done.load(Ordering::Relaxed) {
                let start = Instant::now();
                assert_eq!(c.get("/api/v1/version").status, 200);
                slowest = slowest.max(start.elapsed());
                std::thread::sleep(Duration::from_millis(150));
            }
            slowest
        });
        work();
        done.store(true, Ordering::Relaxed);
        asking.join().unwrap()
    })
}

#[test]
fn conf_sec_10_markdown_renders_in_bounded_time() {
    let s = server();
    let patterns = markdown(TEXT);
    assert!(patterns.len() >= 30);
    let slowest = slowest_answer(&s, || {
        std::thread::scope(|t| {
            for part in patterns.chunks(patterns.len().div_ceil(4)) {
                let s = &s;
                t.spawn(move || {
                    let mut c = s.login("alice", PASSWORD);
                    let token = csrf_token(&c.get("/").body).unwrap();
                    for (name, text) in part {
                        assert!(text.len() <= TEXT, "{name}: {}", text.len());
                        let start = Instant::now();
                        let r = c.post_form(
                            "/-/ui/markdown/preview",
                            &[("_csrf", token.as_str()), ("text", text.as_str())],
                        );
                        let took = start.elapsed();
                        println!("{name}: {took:?}, {} bytes", r.body.len());
                        assert_eq!(r.status, 200, "{name}: {}", r.body);
                        assert!(took < RENDERS_WITHIN, "{name} took {took:?}");
                    }
                });
            }
        });
    });
    println!("slowest answer: {slowest:?}");
    assert!(slowest < ANSWERS_WITHIN, "{slowest:?}");
}

/// Documents in a repository may be larger, and anyone may open them.
#[test]
fn conf_sec_10_markdown_files_leave_the_server_responsive() {
    let s = server();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    git.ok(d.path(), &["init", "-q", "-b", "main", "w"]);
    let len = 1024 * 1024;
    let mut names = Vec::new();
    let documents = markdown(len)
        .into_iter()
        .filter(|(n, _)| n.contains("quotes") || n.contains("table") || n.contains("strong"))
        .map(|(_, t)| ("md", t))
        .chain([
            ("rst", fill("- ", len)),
            ("rst", fill("* - ", len)),
            ("rst", numbered(len, |i| format!("{}a\n\n", " ".repeat(i)))),
            ("rst", fill("a\n\n", len)),
        ]);
    for (i, (ext, text)) in documents.enumerate() {
        let name = format!("{i}.{ext}");
        std::fs::write(w.join(&name), text).unwrap();
        names.push(name);
    }
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Documents"]);
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "main"]);
    let slowest = slowest_answer(&s, || {
        std::thread::scope(|t| {
            for part in names.chunks(names.len().div_ceil(4)) {
                let s = &s;
                t.spawn(move || {
                    let mut c = s.login("alice", PASSWORD);
                    for name in part {
                        let start = Instant::now();
                        let r = c.get(&format!(
                            "/{}/{}/blob/main/{name}",
                            DEMO.namespace, DEMO.name
                        ));
                        let took = start.elapsed();
                        println!("{name}: {took:?}, {} bytes", r.body.len());
                        assert_eq!(r.status, 200, "{name}");
                        assert!(r.body.contains("</html>"), "{name}");
                        assert!(took < 2 * RENDERS_WITHIN, "{name} took {took:?}");
                    }
                });
            }
        });
    });
    println!("slowest answer: {slowest:?}");
    assert!(slowest < ANSWERS_WITHIN, "{slowest:?}");
}

#[test]
fn conf_sec_10_markdown_previews_need_a_signed_in_person() {
    let s = server();
    let mut anonymous = s.client();
    let page = anonymous.get("/-/login").body;
    let token = csrf_token(&page).unwrap();
    let form = [("_csrf", token.as_str()), ("text", "*a*")];
    let r = anonymous.post_form("/-/ui/markdown/preview", &form);
    assert_eq!(r.status, 401, "{}", r.body);
    let mut alice = s.login("alice", PASSWORD);
    let token = csrf_token(&alice.get("/").body).unwrap();
    let form = [("_csrf", token.as_str()), ("text", "*a*")];
    let r = alice.post_form("/-/ui/markdown/preview", &form);
    assert_eq!((r.status, r.body.trim()), (200, "<p><em>a</em></p>"));
}

/// A file's source and blame stay within a size, whatever is in the file,
/// and say what they leave out.
#[test]
fn conf_sec_10_source_and_blame_stay_within_a_size() {
    // Smaller than the default, so that a few hundred commits are enough.
    let s = server_with("[limits]\nsource_max_html_bytes = \"1MiB\"\n");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    git.ok(d.path(), &["init", "-q", "-b", "main", "w"]);
    let len = 1024 * 1024;
    std::fs::write(w.join("empty.txt"), "\n".repeat(len)).unwrap();
    let dense = "1+".repeat(40) + "1;\n";
    std::fs::write(w.join("dense.rs"), fill(&dense, len / 4)).unwrap();
    std::fs::write(w.join("short.rs"), "fn main() {}\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Files"]);
    // A commit for each line, by someone with a long name.
    let commits = 500;
    let name = "n".repeat(500);
    let mut stream = String::new();
    let mut text = String::new();
    for i in 0..commits {
        text.push_str(&format!("{i}\n"));
        stream.push_str(&format!(
            "commit refs/heads/blame\ncommitter {name} <n@example.org> {i} +0000\ndata 1\nx\n\
             M 100644 inline many.txt\ndata {}\n{text}\n",
            text.len()
        ));
    }
    std::fs::write(d.path().join("stream"), stream).unwrap();
    let import = git
        .cmd(&w)
        .args(["fast-import", "--quiet"])
        .stdin(std::fs::File::open(d.path().join("stream")).unwrap())
        .status()
        .unwrap();
    assert!(import.success());
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "main", "blame"]);

    let mut c = s.login("alice", PASSWORD);
    let mut page = |path: &str| {
        let r = c.get(&format!("/{}/{}/{path}", DEMO.namespace, DEMO.name));
        assert_eq!(r.status, 200, "{path}");
        assert!(r.body.contains("</html>"), "{path}");
        println!("{path}: {} bytes", r.body.len());
        assert!(r.body.len() < 5 * len / 4, "{path}: {}", r.body.len());
        r.body
    };
    let cut = "This file has too many lines to display; showing the first ";
    let empty = page("blob/main/empty.txt");
    assert!(empty.contains(cut) && empty.contains(" of 1048576."));
    assert!(empty.contains("1048576 lines") && empty.contains("Download the raw file"));
    assert!(page("blame/main/empty.txt").contains(cut));
    // Too large with highlighting, so it's shown without.
    let dense = page("blob/main/dense.rs");
    assert!(!dense.contains(cut) && !dense.contains("class=\"hl-"));
    let many = page("blame/blame/many.txt");
    assert!(many.contains(cut) && many.contains(" of 500."));
    // Others are shown as before.
    let short = page("blob/main/short.rs");
    assert!(short.contains("class=\"hl-") && !short.contains(cut));
}
