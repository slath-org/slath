// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Waiting on (REVIEW-26): the mergeability API and the readiness card
//! name whom a merge request waits on and since when.

use serde_json::{Value, json};
use slath_tests::http::{create_repo, create_token, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestRepo, TestServer};

const APP: TestRepo = TestRepo {
    namespace: "acme",
    name: "app",
};

struct Setup {
    s: TestServer,
    alice: String,
    bob: String,
    carol: String,
    n: i64,
}

impl Setup {
    fn call(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let r = self.s.client().api(
            method,
            &format!("/api/v1/repos/acme/app{path}"),
            Some(token),
            body.as_ref(),
        );
        let v = if r.body.is_empty() {
            Value::Null
        } else {
            r.json()
        };
        (r.status, v)
    }

    fn api(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.call(token, method, path, body);
        assert!(status < 300, "{method} {path}: {status} {v}");
        v
    }

    fn waiting_on(&self) -> Vec<(String, String, String)> {
        let m = self.api(
            &self.alice,
            "GET",
            &format!("/merge-requests/{}/mergeability", self.n),
            None,
        );
        m["waiting_on"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                let who = w["user"].as_str().or(w["team"].as_str()).unwrap();
                (
                    w["kind"].as_str().unwrap().to_owned(),
                    who.to_owned(),
                    w["since"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }
}

fn post(c: &mut slath_tests::http::Client, page: &str, action: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, action, fields);
    assert_eq!(r.status, 303, "{action}: {}", r.body);
}

/// The private repository acme/app. Bob, carol, and frank write; dave
/// reads and is the team acme/leads. Bob opens a merge request.
fn setup() -> Setup {
    let s = TestServer::start_full(&[DEMO], "");
    for u in ["bob", "carol", "dave", "frank"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    post(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(create_repo(&mut a, "acme", "app", "private").status, 303);
    post(
        &mut a,
        "/acme/-/members",
        "/acme/-/members",
        &[("username", "dave"), ("role", "member")],
    );
    post(
        &mut a,
        "/acme/-/teams",
        "/acme/-/teams",
        &[("name", "leads"), ("description", "")],
    );
    post(
        &mut a,
        "/acme/-/teams/leads",
        "/acme/-/teams/leads/members",
        &[("username", "dave")],
    );
    let alice = create_token(&mut a, "alice", &["repo:write", "mrs:write"]);
    let token = |u: &str| create_token(&mut s.login(u, PASSWORD), u, &["repo:write", "mrs:write"]);
    let mut u = Setup {
        bob: token("bob"),
        carol: token("carol"),
        alice,
        n: 0,
        s,
    };
    for (who, role) in [
        ("bob", "write"),
        ("carol", "write"),
        ("frank", "write"),
        ("dave", "read"),
    ] {
        u.api(
            &u.alice,
            "PUT",
            &format!("/collaborators/{who}"),
            Some(json!({"role": role})),
        );
    }
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let url = u.s.url(&APP);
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
    let m = u.api(
        &u.bob,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "title": "Add a"})),
    );
    u.n = m["number"].as_i64().unwrap();
    u
}

#[test]
fn conf_review_26_waiting_on_names_the_reviewers_and_since_when() {
    let u = setup();
    assert!(u.waiting_on().is_empty());
    u.api(
        &u.bob,
        "PUT",
        &format!("/merge-requests/{}/reviewers", u.n),
        Some(json!({"reviewers": ["carol", "acme/leads"]})),
    );
    u.s.db.execute(
        "UPDATE mr_reviewers SET requested_at = CASE WHEN team_id IS NULL
             THEN timestamptz '2026-03-01T08:00:00Z' ELSE timestamptz '2026-03-02T09:30:00Z' END",
    );
    assert_eq!(
        u.waiting_on(),
        [
            (
                "reviewer".into(),
                "carol".into(),
                "2026-03-01T08:00:00Z".into()
            ),
            (
                "reviewer".into(),
                "acme/leads".into(),
                "2026-03-02T09:30:00Z".into()
            ),
        ]
    );
    // The card shows them at the top, with how long.
    let page =
        u.s.login("alice", PASSWORD)
            .get(&format!("/acme/app/merge-requests/{}", u.n))
            .body;
    assert_eq!(page.matches(r#"<li class="wait-chip"#).count(), 2, "{page}");
    assert!(page.contains(r#"<a href="/acme/-/teams/leads">acme/leads</a>"#));

    // A request for changes blocks it: carol is done, the author's turn
    // starts with her review.
    let (status, r) = u.call(
        &u.carol,
        "POST",
        &format!("/merge-requests/{}/reviews", u.n),
        Some(json!({"verdict": "request_changes", "body": "Not yet."})),
    );
    assert!(status < 300, "{r}");
    let w = u.waiting_on();
    assert_eq!(
        w.iter()
            .map(|(k, who, _)| (k.as_str(), who.as_str()))
            .collect::<Vec<_>>(),
        [("reviewer", "acme/leads"), ("author", "bob")]
    );
    // Asked again (removed, then requested), carol waits again from now.
    for reviewers in [json!(["acme/leads"]), json!(["carol", "acme/leads"])] {
        u.api(
            &u.bob,
            "PUT",
            &format!("/merge-requests/{}/reviewers", u.n),
            Some(json!({"reviewers": reviewers})),
        );
    }
    let w = u.waiting_on();
    let carol = w.iter().find(|(_, who, _)| who == "carol").unwrap();
    assert!(carol.2.as_str() > "2026-03-01T08:00:00Z", "{w:?}");

    // A draft waits on nobody.
    u.api(
        &u.bob,
        "PATCH",
        &format!("/merge-requests/{}", u.n),
        Some(json!({"draft": true})),
    );
    assert!(u.waiting_on().is_empty());
}
