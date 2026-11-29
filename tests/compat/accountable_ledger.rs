// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who answered for a merge request is recorded when it merges (REVIEW-21):
//! the ledger entry `accountable` and the merged event, for merges in
//! Slath and for merges by pushing the target.

use serde_json::{Value, json};

use crate::work_orders::{World, claimed_with};

fn accountable_entries(w: &World, n: i64) -> Vec<Value> {
    let r = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/{n}/ledger"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "accountable")
        .cloned()
        .collect()
}

fn opened(w: &World, token: &str, branch: &str) -> (i64, Value) {
    let r = w.api(
        token,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": branch, "title": format!("From {branch}")})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let start = std::time::Instant::now();
    loop {
        let m = w
            .api(&w.alice, "GET", &format!("/merge-requests/{n}"), None)
            .json();
        if m["revisions"].as_i64() >= Some(1) {
            return (n, m["head_oid"].clone());
        }
        assert!(start.elapsed().as_secs() < 30, "no revision");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[test]
fn conf_review_21_the_ledger_records_who_answered_at_merge() {
    let w = World::start();
    let (_, task, git, dir) = claimed_with(&w, json!({}));
    // Merged in Slath: bob delegated the order.
    let (n, head) = opened(&w, &task, "wo/1/fix");
    assert!(accountable_entries(&w, n).is_empty());
    let r = w.api(
        &w.bob,
        "PATCH",
        &format!("/merge-requests/{n}"),
        Some(json!({"draft": false})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = w.api(
        &w.alice,
        "POST",
        &format!("/merge-requests/{n}/merge"),
        Some(json!({"strategy": "merge-commit", "expected_head_oid": head})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let e = accountable_entries(&w, n);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!(e[0]["reason"], "work_order");
    assert_eq!(e[0]["actor"], "alice");
    assert_eq!(e[0]["detail"]["accountable"]["name"], "bob");
    assert_eq!(e[0]["detail"]["accountable"]["work_order"], 1);
    assert_eq!(
        w.s.db.query_one(
            "SELECT data->'accountable'->>'name' FROM timeline_events WHERE kind = 'merged'"
        ),
        "bob"
    );

    // Merged by pushing its commit to main: alice's own.
    let (m, _) = opened(&w, &w.alice, "topic");
    let url = w.s.url(&slath_tests::server::DEMO);
    let p = dir.path();
    git.ok(p, &["fetch", "-q", &url, "main"]);
    git.ok(p, &["switch", "-q", "--detach", "FETCH_HEAD"]);
    git.ok(p, &["merge", "-q", "--no-edit", "topic"]);
    git.ok(p, &["push", "-q", &url, "HEAD:refs/heads/main"]);
    let start = std::time::Instant::now();
    while w
        .api(&w.alice, "GET", &format!("/merge-requests/{m}"), None)
        .json()["state"]
        != "merged"
    {
        assert!(start.elapsed().as_secs() < 30, "not merged by the push");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let e = accountable_entries(&w, m);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!(e[0]["reason"], "author");
    assert_eq!(e[0]["detail"]["accountable"]["name"], "alice");
}
