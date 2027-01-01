// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Your work", the start page of signed-in people: it lists
//! only what the viewer can read now. Losing access to a repository takes
//! its assigned issues, its star, and the visit off the page and the
//! side menu's switcher; signed-out
//! visitors get Explore at `/` and Explore keeps its own address.

use serde_json::json;
use slath_tests::http::{create_repo, create_token, submit};
use slath_tests::server::{PASSWORD, TestServer};

#[test]
fn conf_rbac_01_your_work_shows_only_what_the_viewer_reads() {
    let s = TestServer::start_with(&[]);
    for u in ["alice", "bob", "carol"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    create_repo(&mut a, "alice", "hidden", "private");
    create_repo(&mut a, "alice", "open", "public");
    let admin = create_token(&mut a, "admin", &["repo:write"]);
    let grant = json!({"role": "read"});
    let r = a.api(
        "PUT",
        "/api/v1/repos/alice/hidden/collaborators/bob",
        Some(&admin),
        Some(&grant),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = submit(
        &mut a,
        "/alice/hidden/issues/new",
        "/alice/hidden/issues",
        &[("title", "Secret walrus"), ("body", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let r = submit(
        &mut a,
        "/alice/hidden/issues/1",
        "/alice/hidden/issues/1/triage/assignees",
        &[("assignees", "bob")],
    );
    assert!(r.status < 400, "{}", r.body);

    // Somebody with nothing to do yet is told how to start, and no longer
    // once there's something.
    let mut c = s.login("carol", PASSWORD);
    let home = c.get("/").body;
    assert!(home.contains("Get started") && home.contains(r#"href="/-/import""#));
    assert!(!home.contains("Review requests <span"), "{home}");
    assert_eq!(c.get("/alice/open").status, 200);
    let home = c.get("/").body;
    assert!(!home.contains("Get started") && home.contains("Review requests <span"));

    // bob opens it, stars it, and finds all of it on his start page.
    let mut b = s.login("bob", PASSWORD);
    assert_eq!(b.get("/alice/hidden").status, 200);
    let r = submit(
        &mut b,
        "/alice/hidden",
        "/alice/hidden/star",
        &[("starred", "true")],
    );
    assert_eq!(r.status, 303);
    let home = b.get("/");
    assert_eq!(home.status, 200);
    assert!(home.body.contains("<h1>Your work</h1>"), "{}", home.body);
    assert!(home.body.contains("Secret walrus"));
    assert_eq!(
        home.body.matches("href=\"/alice/hidden\"").count(),
        2,
        "starred and recent"
    );

    // Without access, none of it shows.
    let r = a.api(
        "DELETE",
        "/api/v1/repos/alice/hidden/collaborators/bob",
        Some(&admin),
        None,
    );
    assert!(r.status < 300, "{}", r.body);
    let home = b.get("/");
    assert_eq!(home.status, 200);
    assert!(!home.body.contains("Secret walrus"), "{}", home.body);
    assert!(!home.body.contains("alice/hidden"), "{}", home.body);
    assert!(!b.get("/-/places").body.contains("alice/hidden"));

    // Signed out, `/` is Explore; Explore has its own address too.
    let mut anon = s.client();
    let r = anon.get("/-/places");
    assert!(matches!(r.status, 303 | 401), "{}", r.status);
    let page = anon.get("/");
    assert!(page.body.contains("<h1>Explore</h1>"));
    assert!(page.body.contains("alice/open") && !page.body.contains("alice/hidden"));
    assert!(anon.get("/-/explore").body.contains("<h1>Explore</h1>"));
    assert!(b.get("/-/explore").body.contains("<h1>Explore</h1>"));
}

/// The names (`repo !n` or `repo #n`) a Your work API list returns.
fn listed(r: &slath_tests::http::Resp, mark: &str) -> Vec<String> {
    r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| format!("{}{mark}{}", i["repository"].as_str().unwrap(), i["number"]))
        .collect()
}

#[test]
fn conf_rbac_01_your_work_lists_follow_read_access() {
    use slath_tests::server::{DEMO, GitClient};
    let s = TestServer::start_with(&[DEMO]);
    s.create_user("bob", PASSWORD, false);
    let mut a = s.login("alice", PASSWORD);
    let alice = create_token(
        &mut a,
        "alice",
        &["user:read", "repo:write", "mrs:write", "issues:write"],
    );
    let mut b = s.login("bob", PASSWORD);
    let bob = create_token(&mut b, "bob", &["user:read", "repo:read"]);
    let api = |t: &str, method: &str, path: &str, body: Option<serde_json::Value>| {
        s.client().api(
            method,
            &format!("/api/v1/repos/alice/demo{path}"),
            Some(t),
            body.as_ref(),
        )
    };
    let r = api(
        &alice,
        "PUT",
        "/collaborators/bob",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    // A merge request by alice asking bob to review, and an issue for bob.
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let url = s.url(&DEMO);
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README"), "x\n").unwrap();
    git.ok(w, &["add", "."]);
    git.ok(w, &["commit", "-q", "-m", "init"]);
    git.ok(w, &["push", "-q", &url, "main"]);
    git.ok(w, &["switch", "-q", "-c", "topic"]);
    std::fs::write(w.join("a.txt"), "a\n").unwrap();
    git.ok(w, &["add", "."]);
    git.ok(w, &["commit", "-q", "-m", "Add a"]);
    git.ok(w, &["push", "-q", &url, "topic"]);
    let r = api(
        &alice,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "title": "Walrus work"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let r = api(
        &alice,
        "PUT",
        &format!("/merge-requests/{n}/reviewers"),
        Some(json!({"reviewers": ["bob"]})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = submit(
        &mut a,
        "/alice/demo/issues/new",
        "/alice/demo/issues",
        &[("title", "Walrus issue"), ("body", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let issue = r
        .header("location")
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let r = submit(
        &mut a,
        &format!("/alice/demo/issues/{issue}"),
        &format!("/alice/demo/issues/{issue}/triage/assignees"),
        &[("assignees", "bob")],
    );
    assert!(r.status < 400, "{}", r.body);

    // Pages and the API list them for the people they concern.
    let user = |t: &str, path: &str| {
        s.client()
            .api("GET", &format!("/api/v1/user/{path}"), Some(t), None)
    };
    assert!(a.get("/-/merge-requests").body.contains("Walrus work"));
    assert_eq!(
        listed(&user(&alice, "merge-requests"), " !"),
        [format!("alice/demo !{n}")]
    );
    assert!(listed(&user(&alice, "merge-requests?role=reviewer"), " !").is_empty());
    assert!(b.get("/-/review-requests").body.contains("Walrus work"));
    assert_eq!(
        listed(&user(&bob, "merge-requests?role=reviewer"), " !"),
        [format!("alice/demo !{n}")]
    );
    assert!(b.get("/-/issues").body.contains("Walrus issue"));
    assert_eq!(
        listed(&user(&bob, "issues"), " #"),
        [format!("alice/demo #{issue}")]
    );
    // The overview counts the same.
    assert!(b.get("/").body.contains("Walrus issue"));

    // A token without repo:read doesn't see the private repository's items.
    let narrow = create_token(&mut b, "narrow", &["user:read"]);
    let r = user(&narrow, "issues");
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(listed(&r, " #").is_empty(), "{}", r.body);
    // Errors: an unknown role, no account, no user:read.
    assert_eq!(user(&bob, "merge-requests?role=owner").status, 422);
    assert_eq!(
        s.client()
            .api("GET", "/api/v1/user/issues", None, None)
            .status,
        401
    );
    let repo_only = create_token(&mut b, "repo-only", &["repo:read"]);
    assert_eq!(user(&repo_only, "issues").status, 403);
    let r = s.client().get("/-/issues");
    assert!(matches!(r.status, 303 | 401), "{}", r.status);

    // bob loses access: his lists empty, on the pages and through the API.
    let r = api(&alice, "DELETE", "/collaborators/bob", None);
    assert!(r.status < 300, "{}", r.body);
    assert!(listed(&user(&bob, "merge-requests?role=reviewer"), " !").is_empty());
    assert!(listed(&user(&bob, "issues"), " #").is_empty());
    for page in ["/-/review-requests", "/-/issues", "/"] {
        let body = b.get(page).body;
        assert!(!body.contains("Walrus"), "{page}: {body}");
    }
}
