// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the search finds in issues.

use serde_json::json;
use slath_tests::server::{PASSWORD, TestServer};

/// A phrase in quotes finds these words next to each other. Phones and word
/// processors write the quotes as curly ones, which means the same.
#[test]
fn a_phrase_can_have_any_kind_of_quotes() {
    let s = TestServer::start();
    let mut alice = s.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "alice", &["repo:write", "issues:write"]);
    for title in ["The login fails after the update", "It fails at the login"] {
        let body = json!({ "title": title });
        let r = s.client().api(
            "POST",
            "/api/v1/repos/alice/demo/issues",
            Some(&token),
            Some(&body),
        );
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let found = |q: &str| {
        let path = format!("/api/v1/search/issues?q={q}");
        let r = s.client().api("GET", &path, Some(&token), None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["items"].as_array().unwrap().len()
    };
    assert_eq!(found("login+fails"), 2);
    for (open, close) in [
        ("%22", "%22"),
        ("%E2%80%9C", "%E2%80%9D"),
        ("%E2%80%9E", "%E2%80%9C"),
        ("%C2%BB", "%C2%AB"),
    ] {
        assert_eq!(found(&format!("{open}login+fails{close}")), 1, "{open}");
    }
}
