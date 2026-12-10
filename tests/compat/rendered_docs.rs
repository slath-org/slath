// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rendered documents in the file view (GIT-15): `.md` and `.rst` files
//! offer Rendered and Source, Rendered first, sanitized alike, with
//! relative links from the file's folder; `README.rst` renders in its
//! folder, after `README.md`.

use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::facts::write;

const GUIDE_RST: &str = "Guide\n=====\n\nSee `the API <../api/index.rst>`_ and `intro <intro.md>`_.\n\n\
.. note::\n\n   Read this first.\n\n.. code-block:: python\n\n   print(1)\n\n\
.. image:: img/logo.png\n   :alt: Logo\n";

const HOSTILE_RST: &str = ".. raw:: html\n\n   <script>alert(1)</script>\n\n\
.. include:: /etc/passwd\n\n`x <javascript:alert(2)>`_\n\n\
.. image:: https://evil.example/t.png\n   :alt: tracker\n";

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
        r#"<span class="syn-nb">print</span><span class="syn-p">(</span>"#,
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
