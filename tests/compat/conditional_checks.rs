// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Conditional required checks (REVIEW-28): a required context can be
//! limited to projects, path classes, or globs, and saving checks what it
//! lists.

use serde_json::{Value, json};
use slath_tests::server::TestServer;

use crate::fork_merge_requests::{api, token};
use crate::tiers::writer;

#[test]
fn conf_review_28_saving_checks_the_entries() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let post = |t: &str, entry: Value| {
        api(
            &s,
            t,
            "POST",
            "/alice/demo/protections",
            Some(json!({
                "pattern": "main",
                "required_status_contexts": ["ci/web"],
                "status_applies_to": entry,
            })),
        )
    };
    let many: Vec<String> = (0..21).map(|i| format!("p{i}")).collect();
    for entry in [
        json!({"ci/other": {"projects": ["web"]}}),
        json!({"ci/web": {"projects": ["Web"]}}),
        json!({"ci/web": {"paths": ["/docs"]}}),
        json!({"ci/web": {"projects": many}}),
    ] {
        let r = post(&alice, entry.clone());
        assert_eq!(r.status, 422, "{entry}: {}", r.body);
        assert!(r.body.contains("status_applies_to"), "{}", r.body);
    }
    // Someone who can't manage protection learns nothing from the body.
    let r = post(&bob, json!({"ci/other": {}}));
    assert_eq!(r.status, 403, "{}", r.body);
    let outsider = {
        s.create_user("mallory", slath_tests::server::PASSWORD, false);
        token(&s, "mallory")
    };
    let r = api(
        &s,
        &outsider,
        "POST",
        "/alice/nothing-here/protections",
        Some(json!({"pattern": "main", "status_applies_to": {"x": {}}})),
    );
    assert_eq!(r.status, 404, "{}", r.body);
    // An empty entry is no entry: always required.
    let r = post(&alice, json!({"ci/web": {}}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["status_applies_to"], json!({}));
}
