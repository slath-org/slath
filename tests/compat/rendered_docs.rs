// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rendered documents in the file view: `.md` and `.rst` files
//! offer Rendered and Source, Rendered first, sanitized alike, with
//! relative links from the file's folder; `README.rst` renders in its
//! folder, after `README.md`. Mermaid blocks in documents become diagram
//! images; in comments they stay code.

use slath_tests::http::create_token;
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::facts::write;

const GUIDE_RST: &str = "Guide\n=====\n\nSee `the API <../api/index.rst>`_ and `intro <intro.md>`_.\n\n\
.. note::\n\n   Read this first.\n\n.. code-block:: python\n\n   print(1)\n\n\
.. image:: img/logo.png\n   :alt: Logo\n";

const HOSTILE_RST: &str = ".. raw:: html\n\n   <script>alert(1)</script>\n\n\
.. include:: /etc/passwd\n\n`x <javascript:alert(2)>`_\n\n\
.. image:: https://evil.example/t.png\n   :alt: tracker\n";

/// A diagram that tries to link out and load what it may not.
const FLOW_MD: &str = "# Flow\n\n```mermaid\n%%{init: {\"securityLevel\": \"loose\", \
\"themeCSS\": \"rect { fill: url(https://evil.example/c) }\"}}%%\nflowchart LR\n  \
accTitle: Request flow\n  accDescr: A request is parsed and answered\n  \
request[\"<img src=https://evil.example/i.png> Request\"] --> answer[Answer]\n  \
click request \"javascript:alert(1)\"\n  click answer \"https://evil.example/\"\n```\n";

const FLOW_RST: &str = "Flow\n====\n\n.. mermaid::\n\n   sequenceDiagram\n     \
Alice->>Bob: Hello\n\n.. code-block:: mermaid\n\n   pie\n     \"Dogs\" : 3\n";

fn seed(s: &TestServer, git: &GitClient, d: &std::path::Path) {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README.md", b"# Demo\n");
    write(&w, "docs/guide.rst", GUIDE_RST.as_bytes());
    write(
        &w,
        "docs/intro.md",
        b"# Intro\n\n[Guide](guide.rst) ![logo](img/logo.png)\n",
    );
    write(&w, "docs/hostile.rst", HOSTILE_RST.as_bytes());
    write(&w, "docs/README.rst", b"Docs\n====\n\nThe *docs* folder.\n");
    write(&w, "docs/notes.txt", b"plain\n");
    write(&w, "docs/flow.md", FLOW_MD.as_bytes());
    write(&w, "docs/flow.rst", FLOW_RST.as_bytes());
    write(
        &w,
        "diagrams/README.md",
        b"# Diagrams\n\n```mermaid\nflowchart TB\n  a --> b\n```\n",
    );
    write(&w, "both/README.md", b"# From Markdown\n");
    write(
        &w,
        "both/README.rst",
        b"From reStructuredText\n=====================\n",
    );
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Docs"]);
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "main"]);
}

#[test]
fn conf_git_15_documents_render_with_local_links_and_keep_their_source() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    let rst = alice.get("/alice/demo/blob/main/docs/guide.rst").body;
    for want in [
        r#"aria-current="page">Rendered</a>"#,
        r#"href="/alice/demo/blob/main/docs/guide.rst?view=source">Source</a>"#,
        ">Guide</h1>",
        "Read this first.",
        // The code block is highlighted as in the code view.
        r#"<span class="hl-nb">print</span><span class="hl-p">(</span>"#,
        r#"href="/alice/demo/tree/main/api/index.rst""#,
        r#"href="/alice/demo/tree/main/docs/intro.md""#,
        r#"src="/alice/demo/raw/main/docs/img/logo.png""#,
    ] {
        assert!(rst.contains(want), "{want}: {rst}");
    }
    assert!(!rst.contains(r#"id="L1""#), "no lines when rendered");
    let md = alice.get("/alice/demo/blob/main/docs/intro.md").body;
    assert!(md.contains(">Intro</h1>"), "{md}");
    assert!(
        md.contains(r#"href="/alice/demo/tree/main/docs/guide.rst""#),
        "{md}"
    );
    // Source: the code view with its line anchors.
    let source = alice
        .get("/alice/demo/blob/main/docs/guide.rst?view=source")
        .body;
    assert!(source.contains(r#"id="L1""#), "{source}");
    assert!(
        source.contains(r#"aria-current="page">Source</a>"#),
        "{source}"
    );
    assert!(!source.contains(">Guide</h1>"), "{source}");
    // Other files have no views.
    let txt = alice.get("/alice/demo/blob/main/docs/notes.txt").body;
    assert!(
        !txt.contains("?view=source") && txt.contains(r#"id="L1""#),
        "{txt}"
    );
    assert!(txt.contains(", 1 line</span>"), "{txt}");
    // READMEs: reStructuredText in its folder; Markdown first when both.
    let docs = alice.get("/alice/demo/tree/main/docs").body;
    assert!(
        docs.contains(">Docs</h1>") && docs.contains("<em>docs</em>"),
        "{docs}"
    );
    let both = alice.get("/alice/demo/tree/main/both").body;
    assert!(
        both.contains("From Markdown") && !both.contains("From reStructuredText</h1>"),
        "{both}"
    );
}

#[test]
fn conf_git_15_hostile_documents_stay_inert() {
    let s = TestServer::start_full(&[DEMO], "[ui]\nexternal_images = false\n");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/blob/main/docs/hostile.rst").body;
    let doc = page
        .split(r#"<div class="markdown" hx-ignore>"#)
        .nth(1)
        .and_then(|r| r.split("</div>").next())
        .unwrap_or_else(|| panic!("{page}"));
    for bad in ["<script", "alert(1)", "javascript:", "root:", "<img"] {
        assert!(!doc.contains(bad), "{bad}: {doc}");
    }
    assert!(
        doc.contains(r#"href="https://evil.example/t.png""#) && doc.contains("tracker</a>"),
        "{doc}"
    );
}

/// The `<img>` tags of a page's diagrams.
fn diagram_images(page: &str) -> Vec<&str> {
    page.split(r#"<img class="diagram-"#)
        .skip(1)
        .map(|rest| &rest[..rest.find('>').unwrap_or(rest.len())])
        .collect()
}

#[test]
fn conf_git_15_mermaid_in_documents_becomes_sanitized_diagrams() {
    let s = TestServer::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    seed(&s, &git, d.path());
    let mut alice = s.login("alice", PASSWORD);

    let md = alice.get("/alice/demo/blob/main/docs/flow.md").body;
    assert_eq!(
        md.matches(r#"<figure class="diagram" data-diagram>"#)
            .count(),
        1,
        "{md}"
    );
    let images = diagram_images(&md);
    assert_eq!(images.len(), 2, "one per theme: {md}");
    assert!(images[0].starts_with(r#"light" src="data:image/svg+xml,"#));
    assert!(images[1].starts_with(r#"dark" src="data:image/svg+xml,"#));
    for img in &images {
        assert!(
            img.contains(r#"alt="Request flow: A request is parsed and answered""#),
            "{img}"
        );
        // Nothing in the drawing links, scripts, or loads from elsewhere
        // (letters stay as they are in the data URL).
        for bad in [
            "javascript",
            "evil.example",
            "%3Cscript",
            "foreignObject",
            "%3Ca%20",
        ] {
            assert!(!img.contains(bad), "{bad}: {img}");
        }
    }
    assert!(
        md.contains("<summary>Diagram source<span class=\"disclosure-indicator\">"),
        "{md}"
    );

    let rst = alice.get("/alice/demo/blob/main/docs/flow.rst").body;
    assert_eq!(
        rst.matches(r#"<figure class="diagram" data-diagram>"#)
            .count(),
        2,
        "{rst}"
    );

    let readme = alice.get("/alice/demo/tree/main/diagrams").body;
    assert_eq!(diagram_images(&readme).len(), 2, "{readme}");

    // Source stays the text.
    let source = alice
        .get("/alice/demo/blob/main/docs/flow.md?view=source")
        .body;
    assert!(!source.contains("<figure class=\"diagram\""), "{source}");

    // Comments keep Mermaid as code.
    let t = create_token(&mut alice, "t", &["repo:write", "issues:write"]);
    let r = alice.api(
        "POST",
        "/api/v1/repos/alice/demo/issues",
        Some(&t),
        Some(&serde_json::json!({"title": "d", "body": FLOW_MD})),
    );
    let html = r.json()["body_html"].as_str().unwrap().to_owned();
    assert!(
        html.contains(r#"<code class="language-mermaid">"#),
        "{html}"
    );
    assert!(
        !html.contains("<figure") && !html.contains("data:"),
        "{html}"
    );
}
