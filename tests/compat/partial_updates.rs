// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A `PATCH` with one field changes that field and nothing else.

use serde_json::{Value, json};
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::TestServer;

const PW: &str = "correct horse battery staple";

#[test]
fn conf_api_01_a_patch_keeps_what_it_does_not_name() {
    let hooks = "[webhooks]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";
    let s = TestServer::start_full(&[], hooks);
    s.create_user("alice", PW, false);
    let mut a = s.login("alice", PW);
    create_repo(&mut a, "alice", "app", "private");
    let scopes = ["repo:write", "issues:write", "user:write"];
    let token = create_token(&mut a, "x", &scopes);
    let mut c = s.client();
    let mut api = |method: &str, path: &str, body: &Value| {
        let r = c.api(method, &format!("/api/v1{path}"), Some(&token), Some(body));
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        r.json()
    };
    let repo = "/repos/alice/app";
    // Where to create it, with what, its address (`{}` is its ID), what
    // fills in the rest, and the one field that changes then.
    let things = [
        (
            format!("{repo}/labels"),
            json!({"name": "broken", "color": "aa0000"}),
            format!("{repo}/labels/broken"),
            json!({"description": "Doesn't work"}),
            json!({"color": "00aa00"}),
        ),
        (
            format!("{repo}/milestones"),
            json!({"title": "Spring"}),
            format!("{repo}/milestones/{{}}"),
            json!({"description": "Flowers", "due_on": "2030-04-01"}),
            json!({"title": "Summer"}),
        ),
        (
            format!("{repo}/issues"),
            json!({"title": "Crash", "body": "On start"}),
            format!("{repo}/issues/1"),
            json!({"labels": ["broken"], "assignees": ["alice"], "milestone": "Summer"}),
            json!({"title": "Crash on start"}),
        ),
        (
            format!("{repo}/webhooks"),
            json!({"url": "http://127.0.0.1:9/hook", "events": ["push"]}),
            format!("{repo}/webhooks/{{}}"),
            json!({"events": ["push", "issue"], "payload": "ids"}),
            json!({"active": false}),
        ),
        (
            "/orgs".to_owned(),
            json!({"name": "acme"}),
            "/orgs/acme".to_owned(),
            json!({"display_name": "Acme", "description": "Anvils"}),
            json!({"display_name": "Acme Inc."}),
        ),
    ];
    for (list, new, one, rest, change) in things {
        let made = api("POST", &list, &new);
        let one = one.replace("{}", made["id"].as_str().unwrap_or_default());
        let mut expected = api("PATCH", &one, &rest);
        let after = api("PATCH", &one, &change);
        for (field, value) in change.as_object().unwrap() {
            assert_ne!(&expected[field], value, "{one}: nothing to change");
            expected[field] = value.clone();
        }
        for (field, value) in expected.as_object().unwrap() {
            if field != "updated_at" {
                assert_eq!(&after[field], value, "{one}: {field} after {change}");
            }
        }
    }
}
