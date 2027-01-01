// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A repository's settings are saved together: a mistake in one changes
//! none of them.

use serde_json::{Value, json};
use slath_tests::http::submit;
use slath_tests::server::{PASSWORD, TestServer};

const PATH: &str = "/api/v1/repos/alice/demo";

#[test]
fn a_mistake_in_a_request_changes_no_setting() {
    let s = TestServer::start();
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "settings", &["repo:write"]);
    let api = |method: &str, path: &str, body: Option<&Value>| {
        s.client().api(method, path, Some(&token), body)
    };
    let other = json!({"namespace": "alice", "name": "other", "visibility": "private"});
    assert_eq!(api("POST", "/api/v1/repos", Some(&other)).status, 201);
    let before = api("GET", PATH, None).json();
    for (field, bad) in [
        ("default_branch", json!("not a branch")),
        ("stalled_after_days", json!(0)),
        ("review_reminder_days", json!([7, 2])),
        ("change_source_prefix", json!("a b-")),
        ("ai_disclosure", json!("sometimes")),
        ("outside_merge_requests", json!("nobody")),
        ("outside_open_max", json!(101)),
        ("context_detail", json!("everything")),
        ("visibility", json!("secret")),
        ("name", json!("other")),
    ] {
        let mut all = json!({
            "description": "New",
            "private_reports": true,
            "stalled_after_days": 30,
            "review_reminder_days": [3],
            "change_source_prefix": "review/",
            "ai_disclosure": "everyone",
            "outside_merge_requests": "members",
            "outside_open_max": 5,
            "context_detail": "full",
            "visibility": "private",
            "name": "renamed",
        });
        all[field] = bad;
        let r = api("PATCH", PATH, Some(&all));
        assert_eq!(r.status, 422, "{field}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], field, "{}", r.body);
        let mut after = api("GET", PATH, None).json();
        after["updated_at"] = before["updated_at"].clone();
        assert_eq!(after, before, "{field}");
    }
    // All mistakes at once.
    let wrong = json!({"stalled_after_days": 0, "ai_disclosure": "x", "outside_open_max": 0});
    let r = api("PATCH", PATH, Some(&wrong)).json();
    let fields: Vec<_> = r["errors"].as_array().unwrap().iter().collect();
    let fields: Vec<_> = fields
        .iter()
        .map(|e| e["field"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        ["stalled_after_days", "ai_disclosure", "outside_open_max"]
    );
}

#[test]
fn a_mistake_in_the_form_changes_no_setting_and_keeps_what_was_entered() {
    let s = TestServer::start();
    let mut alice = s.login("alice", PASSWORD);
    let settings = || {
        s.db.query_one(
            "SELECT concat_ws(' ', coalesce(stalled_after_days, 0), review_reminder_days,
                 change_source_prefix, ai_disclosure, outside_merge_requests,
                 coalesce(outside_open_max, 0))
               FROM repositories WHERE name = 'demo'",
        )
    };
    let logged = || {
        s.db.query_one(
            "SELECT coalesce(string_agg(action, ' ' ORDER BY action), '') FROM audit_events
              WHERE action LIKE 'repo.%' AND action <> 'repo.create'",
        )
    };
    let mut save = |days: &str, reminders: &str| {
        submit(
            &mut alice,
            "/alice/demo/settings/general",
            "/alice/demo/settings/merge-requests",
            &[
                ("stalled_after_days", days),
                ("review_reminder_days", reminders),
                ("change_source_prefix", "review/"),
                ("ai_disclosure", "everyone"),
                ("outside_merge_requests", "triage"),
                ("outside_open_max", "5"),
            ],
        )
    };
    let before = settings();
    let r = save("30", "7, 2");
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!((settings(), logged()), (before, String::new()));
    assert!(
        r.body
            .contains("List the ages from the shortest, each once.")
    );
    for entered in [
        r#"name="stalled_after_days" type="number" inputmode="numeric" min="1" max="365" value="30""#,
        r#"autocomplete="off" value="7, 2""#,
        r#"spellcheck="false" value="review/""#,
        r#"min="1" max="100" value="5""#,
    ] {
        assert!(r.body.contains(entered), "{entered}: {}", r.body);
    }
    let r = save("30", "2, 7");
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(settings(), "30 {2,7} review/ everyone triage 5");
    // Only what has changed is in the log.
    let changes = logged();
    assert_eq!(save("31", "2, 7").status, 303);
    assert_eq!(logged(), format!("{changes} repo.stalled_after"));
}
