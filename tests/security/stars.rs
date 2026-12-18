// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stars (RBAC-01, API-01): starring needs read access (404 otherwise,
//! 401 anonymously, 403 for a token without `user:write`); stars are
//! private to their owner; like every token reaching a private
//! repository, a token also needs `repo:read` for it; a starred repository the person lost access to
//! isn't listed, and is again once access comes back.

use serde_json::json;
use slath_tests::http::{create_repo, create_token, submit};
use slath_tests::server::{PASSWORD, TestServer};

fn names(r: &slath_tests::http::Resp) -> Vec<String> {
    r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["full_name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn conf_rbac_01_stars_are_private_and_follow_read_access() {
    let s = TestServer::start_with(&[]);
    for u in ["alice", "bob", "carol"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    create_repo(&mut a, "alice", "open", "public");
    create_repo(&mut a, "alice", "hidden", "private");
    let admin = create_token(&mut a, "admin", &["repo:write"]);
    let grant = json!({"role": "read"});
    let r = a.api(
        "PUT",
        "/api/v1/repos/alice/hidden/collaborators/bob",
        Some(&admin),
        Some(&grant),
    );
    assert!(r.status < 300, "{}", r.body);

    // bob stars the public one from its page and returns there.
    let mut b = s.login("bob", PASSWORD);
    let r = submit(
        &mut b,
        "/alice/open/commits",
        "/alice/open/star",
        &[("starred", "true"), ("next", "/alice/open/commits")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(r.header("location"), Some("/alice/open/commits"));
    assert!(b.get("/alice/open").body.contains(">Unstar<"));
    // An outside target falls back to a local one.
    let r = submit(
        &mut b,
        "/alice/open",
        "/alice/open/star",
        &[("starred", "true"), ("next", "//evil.example/")],
    );
    assert_eq!(r.header("location"), Some("/"));

    // The private one through the API, as a reader.
    let write = create_token(&mut b, "write", &["user:write", "repo:read"]);
    let r = b.api(
        "PUT",
        "/api/v1/user/starred/alice/hidden",
        Some(&write),
        None,
    );
    assert_eq!(r.status, 204, "{}", r.body);
    let r = b.api(
        "PUT",
        "/api/v1/user/starred/alice/hidden",
        Some(&write),
        None,
    );
    assert_eq!(r.status, 204, "starring twice is fine");
    let read = create_token(&mut b, "read", &["user:read", "repo:read"]);
    let r = b.api("GET", "/api/v1/user/starred", Some(&read), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(names(&r), ["alice/hidden", "alice/open"]);

    // Without access: 404 whichever way, and nothing to list.
    let mut c = s.login("carol", PASSWORD);
    let cw = create_token(&mut c, "write", &["user:write", "repo:read"]);
    for m in ["PUT", "DELETE"] {
        let r = c.api(m, "/api/v1/user/starred/alice/hidden", Some(&cw), None);
        assert_eq!(r.status, 404, "{m}: {}", r.body);
    }
    let r = submit(
        &mut c,
        "/alice/open",
        "/alice/hidden/star",
        &[("starred", "true")],
    );
    assert_eq!(r.status, 404);
    let r = c.api("GET", "/api/v1/user/starred", Some(&cw), None);
    assert!(names(&r).is_empty(), "stars are private: {}", r.body);
    // Anonymous callers and tokens without the scope.
    let r = s
        .client()
        .api("PUT", "/api/v1/user/starred/alice/open", None, None);
    assert_eq!(r.status, 401);
    assert!(!s.client().get("/alice/open").body.contains(">Star<"));
    let narrow = create_token(&mut b, "narrow", &["repo:read"]);
    let r = b.api(
        "PUT",
        "/api/v1/user/starred/alice/open",
        Some(&narrow),
        None,
    );
    assert_eq!(r.status, 403);
    let r = b.api("GET", "/api/v1/user/starred", Some(&narrow), None);
    assert_eq!(r.status, 403);

    // Losing access hides the star; getting it back shows it again.
    let r = a.api(
        "DELETE",
        "/api/v1/repos/alice/hidden/collaborators/bob",
        Some(&admin),
        None,
    );
    assert!(r.status < 300, "{}", r.body);
    let r = b.api("GET", "/api/v1/user/starred", Some(&read), None);
    assert_eq!(names(&r), ["alice/open"]);
    assert!(!r.body.contains("hidden"));
    let r = b.api(
        "DELETE",
        "/api/v1/user/starred/alice/hidden",
        Some(&write),
        None,
    );
    assert_eq!(r.status, 404, "unstarring needs access too");
    let r = a.api(
        "PUT",
        "/api/v1/repos/alice/hidden/collaborators/bob",
        Some(&admin),
        Some(&grant),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = b.api("GET", "/api/v1/user/starred", Some(&read), None);
    assert_eq!(names(&r), ["alice/hidden", "alice/open"]);

    // Unstarring, also through the page's form.
    let r = b.api(
        "DELETE",
        "/api/v1/user/starred/alice/hidden",
        Some(&write),
        None,
    );
    assert_eq!(r.status, 204);
    let r = submit(
        &mut b,
        "/alice/open",
        "/alice/open/star",
        &[("starred", "false")],
    );
    assert_eq!(r.status, 303);
    let r = b.api("GET", "/api/v1/user/starred", Some(&read), None);
    assert!(names(&r).is_empty(), "{}", r.body);
    assert!(b.get("/alice/open").body.contains(">Star<"));
}
