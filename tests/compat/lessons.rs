// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review lessons become instructions: from a review thread, a person who
//! can push proposes an edit of an agent instruction file. Slath writes the
//! commit on the target branch, on a new branch, and opens an ordinary
//! merge request, which push protection and the sensitive-path
//! requirement treat like any other; the file's history links the thread
//! for those who can read it.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::http::{Client, csrf_token};
use slath_tests::server::{DEMO, GitClient, PASSWORD};

use crate::facts::write;
use crate::work_orders::{World, wait_revisions};

/// main with two instruction files; bob's merge request changes
/// `src/web/a.ts`, and alice started a thread on its line. The merge
/// request's number and the thread's ID.
fn fixture(w: &World, git: &GitClient, p: &Path) -> (i64, String) {
    let url = w.s.url(&DEMO);
    git.ok(p, &["init", "-q", "-b", "main"]);
    write(p, "AGENTS.md", b"Be careful.\n");
    write(p, "src/web/AGENTS.md", b"Web rules.\n");
    write(p, "src/web/a.ts", b"let x = 1;\n");
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "init"]);
    git.ok(p, &["push", "-q", &url, "main"]);
    git.ok(p, &["switch", "-q", "-c", "topic"]);
    write(p, "src/web/a.ts", b"var x = 1;\n");
    git.ok(p, &["commit", "-q", "-am", "Use var"]);
    git.ok(p, &["push", "-q", &url, "topic"]);
    git.ok(p, &["switch", "-q", "main"]);
    let r = w.api(
        &w.bob,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "title": "Use var"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    wait_revisions(w, n, 1);
    let r = w.api(
        &w.alice,
        "POST",
        &format!("/merge-requests/{n}/threads"),
        Some(json!({"body": "Don't use var here; we use const.",
                    "path": "src/web/a.ts", "line_start": 1})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    (n, r.json()["id"].as_str().unwrap().to_owned())
}

fn rev_parse(git: &GitClient, p: &Path, rev: &str) -> String {
    git.ok(p, &["rev-parse", rev]).trim().to_owned()
}

/// Submits the lesson form at `page` with `fields`.
fn submit(c: &mut Client, page: &str, fields: &[(&str, &str)]) -> slath_tests::http::Resp {
    let token = csrf_token(&c.get("/").body).unwrap();
    let mut all = vec![("_csrf", token.as_str())];
    all.extend_from_slice(fields);
    c.post_form(page, &all)
}

#[test]
fn conf_agent_23_a_thread_becomes_an_instruction_change() {
    let w = World::start();
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let (n, thread) = fixture(&w, &git, p);
    let mr_page = format!("/alice/demo/merge-requests/{n}");
    let page = format!("{mr_page}/threads/{thread}/lesson");
    let mut alice = w.s.login("alice", PASSWORD);

    // People who can push see the way to it on the thread.
    let shown = alice.get(&mr_page);
    assert!(
        shown.body.contains(&format!("href=\"{page}\"")),
        "{}",
        shown.body
    );
    let mut carol = w.s.login("carol", PASSWORD);
    assert!(!carol.get(&mr_page).body.contains("/lesson\""));

    // Two files: a choice, the one next to the thread's file first.
    let r = alice.get(&page);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("we use const."), "{}", r.body);
    let near = r.body.find("value=\"src/web/AGENTS.md\" checked").unwrap();
    let root = r.body.find("value=\"AGENTS.md\"").unwrap();
    assert!(near < root, "{}", r.body);
    assert!(!r.body.contains("<textarea"), "{}", r.body);

    // The chosen file as it is on the target branch.
    let r = alice.get(&format!("{page}?path=src/web/AGENTS.md"));
    assert_eq!(r.status, 200, "{}", r.body);
    let blob = rev_parse(&git, p, "main:src/web/AGENTS.md");
    assert!(r.body.contains(&format!("value=\"{blob}\"")), "{}", r.body);
    assert!(r.body.contains(">Web rules.\n</textarea>"), "{}", r.body);
    assert!(
        r.body
            .contains(&format!("value=\"Review lesson from !{n}\"")),
        "{}",
        r.body
    );

    let base = [("path", "src/web/AGENTS.md"), ("base_blob", blob.as_str())];
    let title = format!("Review lesson from !{n}");
    let with = |text: &'static str| {
        let mut f = base.to_vec();
        f.extend([("text", text), ("title", title.as_str())]);
        f
    };
    // Nothing changed, or not an instruction file: the form says why.
    let r = submit(&mut alice, &page, &with("Web rules.\r\n"));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        r.body.contains("The text is the same as on main."),
        "{}",
        r.body
    );
    let r = submit(
        &mut alice,
        &page,
        &[("path", "src/web/a.ts"), ("text", "x"), ("base_blob", "")],
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        r.body.contains("Choose an agent instruction file"),
        "{}",
        r.body
    );
    // Push protection looks at what the edit adds.
    w.s.db
        .execute("UPDATE repositories SET push_protection = 'block'");
    let (_, secret) = slath_core::secret_scan::samples()
        .into_iter()
        .find(|(r, _)| *r == "github-token")
        .unwrap();
    let leaky = format!("Web rules.\ntoken = {secret}\n");
    let mut f = base.to_vec();
    f.extend([("text", leaky.as_str()), ("title", "T")]);
    let r = submit(&mut alice, &page, &f);
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("looks like a secret"), "{}", r.body);
    // The file changed since the form showed it.
    let mut f = with("Web rules.\nUse const.\n");
    f[1] = ("base_blob", "0000000000000000000000000000000000000000");
    let r = submit(&mut alice, &page, &f);
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(
        w.s.db
            .query_one("SELECT count(*)::text FROM merge_requests"),
        "1"
    );

    // Proposed: a branch with one commit on main, and a merge request.
    let r = submit(
        &mut alice,
        &page,
        &with("Web rules.\r\nUse const, never var.\r\n"),
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let k = n + 1;
    let lesson = format!("/alice/demo/merge-requests/{k}");
    assert_eq!(r.header("location"), Some(lesson.as_str()));
    let m = w
        .api(&w.alice, "GET", &format!("/merge-requests/{k}"), None)
        .json();
    let branch = format!("lesson/{n}-{}", &thread[..8]);
    assert_eq!(m["source_branch"], branch.as_str(), "{m}");
    assert_eq!(m["target_branch"], "main");
    assert_eq!(m["title"], title.as_str());
    assert!(
        m["description"]
            .as_str()
            .unwrap()
            .contains(&format!("{mr_page}#thread-{thread}")),
        "{m}"
    );
    wait_revisions(&w, k, 1);
    let url = w.s.url(&DEMO);
    git.ok(p, &["fetch", "-q", &url, &branch]);
    let commit = rev_parse(&git, p, "FETCH_HEAD");
    assert_eq!(
        rev_parse(&git, p, "FETCH_HEAD^"),
        rev_parse(&git, p, "main")
    );
    assert_eq!(
        git.ok(p, &["show", "FETCH_HEAD:src/web/AGENTS.md"]),
        "Web rules.\nUse const, never var.\n"
    );
    assert_eq!(
        git.ok(p, &["diff", "--name-only", "main", "FETCH_HEAD"])
            .trim(),
        "src/web/AGENTS.md"
    );
    assert_eq!(
        git.ok(p, &["log", "-1", "--format=%an|%cn|%s", "FETCH_HEAD"])
            .trim(),
        format!("alice|alice|{title}")
    );

    // An ordinary merge request: the fact, and on a protected target a
    // maintainer's approval.
    let r = w.api(
        &w.alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "main"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let facts = w
        .api(&w.alice, "GET", &format!("/merge-requests/{k}/facts"), None)
        .json();
    assert!(
        facts["classes"]
            .as_array()
            .unwrap()
            .contains(&json!({"class": "instructions", "paths": ["src/web/AGENTS.md"]})),
        "{facts}"
    );
    let mergeable = w
        .api(
            &w.alice,
            "GET",
            &format!("/merge-requests/{k}/mergeability"),
            None,
        )
        .json();
    let sensitive = mergeable["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "sensitive_paths")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(sensitive["state"], "unmet", "{mergeable}");
    assert_eq!(
        w.s.db.query_one(
            "SELECT count(*)::text FROM audit_events WHERE action = 'mr.propose_instruction_change'"
        ),
        "1"
    );

    // The thread points at it while it's open, in place of the link.
    let shown = carol.get(&mr_page).body;
    assert!(shown.contains("instruction change proposed in"), "{shown}");
    assert!(shown.contains(&format!("href=\"{lesson}\"")), "{shown}");
    assert!(!alice.get(&mr_page).body.contains(&page));

    // The file's history links the thread, on the branch and once landed.
    let link = format!("href=\"{mr_page}#thread-{thread}\">From a review thread on !{n}</a>");
    for c in [&mut alice, &mut carol] {
        let h = c.get(&format!("/alice/demo/commits/{branch}/src/web/AGENTS.md"));
        assert_eq!(h.status, 200, "{}", h.body);
        assert!(h.body.contains(&link), "{}", h.body);
    }
    git.ok(
        p,
        &["push", "-q", &url, &format!("{commit}:refs/heads/main")],
    );
    let h = carol.get("/alice/demo/commits/main/src/web/AGENTS.md").body;
    assert!(h.contains(&link), "{h}");
    // Other commits don't get it, and nobody else sees the history.
    let h = carol.get("/alice/demo/commits/main/src/web/a.ts").body;
    assert!(!h.contains("From a review thread"), "{h}");
    w.s.create_user("erin", PASSWORD, false);
    let mut erin = w.s.login("erin", PASSWORD);
    assert_eq!(
        erin.get("/alice/demo/commits/main/src/web/AGENTS.md")
            .status,
        404
    );
}

#[test]
fn conf_agent_23_only_people_who_can_push_start_it() {
    let w = World::start();
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let (n, thread) = fixture(&w, &git, dir.path());
    let page = format!("/alice/demo/merge-requests/{n}/threads/{thread}/lesson");
    let fields = [
        ("path", "AGENTS.md"),
        ("text", "Be careful.\nAsk first.\n"),
        ("title", "T"),
    ];

    // A reader can't; someone who can't read the repository gets 404.
    let mut carol = w.s.login("carol", PASSWORD);
    assert_eq!(carol.get(&page).status, 403);
    assert_eq!(submit(&mut carol, &page, &fields).status, 403);
    let mut dave = w.s.login("dave", PASSWORD);
    assert_eq!(dave.get(&page).status, 404);
    assert_eq!(submit(&mut dave, &page, &fields).status, 404);
    // A bot has no session for the form, and its token doesn't open it.
    let r =
        w.s.client()
            .get_with(&page, &[("authorization", &format!("Bearer {}", w.agent))]);
    assert_ne!(r.status, 200, "{}", r.body);
    // An unknown thread is missing.
    let mut bob = w.s.login("bob", PASSWORD);
    let other = format!(
        "/alice/demo/merge-requests/{n}/threads/{}/lesson",
        uuid::Uuid::nil()
    );
    assert_eq!(bob.get(&other).status, 404);
    // Branch protection applies to the new branch as to a push.
    let r = w.api(
        &w.alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "lesson/*", "push_role": "maintain"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let blob = rev_parse(&git, dir.path(), "main:AGENTS.md");
    let mut f = fields.to_vec();
    f.push(("base_blob", &blob));
    let r = submit(&mut bob, &page, &f);
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("needs a higher role to push"), "{}", r.body);
    assert_eq!(
        w.s.db
            .query_one("SELECT count(*)::text FROM merge_requests"),
        "1"
    );
    // A maintainer can; a second proposal from the thread gets the next
    // branch name.
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/bob",
        Some(json!({"role": "maintain"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = submit(&mut bob, &page, &f);
    assert_eq!(r.status, 303, "{}", r.body);
    let r = w.api(
        &w.alice,
        "PATCH",
        &format!("/merge-requests/{}", n + 1),
        Some(json!({"state": "closed"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let shown = bob.get(&format!("/alice/demo/merge-requests/{n}")).body;
    assert!(shown.contains(&format!("href=\"{page}\"")), "{shown}");
    let r = submit(&mut bob, &page, &f);
    assert_eq!(r.status, 303, "{}", r.body);
    let m = w
        .api(&w.alice, "GET", &format!("/merge-requests/{}", n + 2), None)
        .json();
    assert_eq!(
        m["source_branch"],
        format!("lesson/{n}-{}-2", &thread[..8]).as_str(),
        "{m}"
    );
}
