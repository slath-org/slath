// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Your work", the start page of signed-in people (RBAC-01): it lists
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
    for u in ["alice", "bob"] {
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
