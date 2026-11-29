// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The accountable person (REVIEW-21): every merge request has one person
//! who answers for it, whose approval never counts for it.

use serde_json::{Value, json};

use crate::work_orders::{World, claimed_with};

fn mr(w: &World, token: &str, n: i64) -> Value {
    let r = w.api(token, "GET", &format!("/merge-requests/{n}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

fn open(w: &World, token: &str, branch: &str) -> i64 {
    let r = w.api(
        token,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": branch, "title": format!("From {branch}")})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    r.json()["number"].as_i64().unwrap()
}

/// The requirement `key` of `n`'s mergeability, if listed.
fn requirement(w: &World, n: i64, key: &str) -> Option<Value> {
    let r = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/{n}/mergeability"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == key)
        .cloned()
}

/// Waits until `n` has its first revision.
fn revised(w: &World, n: i64) {
    let start = std::time::Instant::now();
    while mr(w, &w.alice, n)["revisions"].as_i64() < Some(1) {
        assert!(start.elapsed().as_secs() < 30, "no revision");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn review(w: &World, token: &str, n: i64, verdict: &str) {
    let r = w.api(
        token,
        "POST",
        &format!("/merge-requests/{n}/reviews"),
        Some(json!({"verdict": verdict, "body": ""})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
}

#[test]
fn conf_review_21_every_merge_request_has_one_accountable_person() {
    let w = World::start();
    let (_, task, _git, _dir) = claimed_with(&w, json!({}));
    // A person's own: the author, and the merge box adds nothing.
    let own = open(&w, &w.alice, "topic");
    assert_eq!(
        mr(&w, &w.alice, own)["accountable"],
        json!({"name": "alice", "how": "author", "work_order": null, "offered_to": null})
    );
    revised(&w, own);
    assert_eq!(requirement(&w, own, "accountable"), None);
    // A work order's: bob delegated it.
    let order = open(&w, &task, "wo/1/fix");
    let acc = &mr(&w, &w.alice, order)["accountable"];
    assert_eq!(
        (&acc["name"], &acc["how"], &acc["work_order"]),
        (&json!("bob"), &json!("work_order"), &json!(1))
    );
    revised(&w, order);
    let row = requirement(&w, order, "accountable").unwrap();
    assert_eq!(row["state"], "met");
    assert_eq!(
        row["reason"],
        "bob is accountable for it, having delegated work order 1."
    );
    // Any other bot's: its owning user.
    let theirs = open(&w, &w.agent, "wo/1/other");
    let acc = &mr(&w, &w.alice, theirs)["accountable"];
    assert_eq!(
        (&acc["name"], &acc["how"]),
        (&json!("alice"), &json!("bot_owner"))
    );
}

#[test]
fn conf_review_21_the_accountable_persons_approval_never_counts() {
    let w = World::start();
    let (_, task, _git, _dir) = claimed_with(&w, json!({}));
    let n = open(&w, &task, "wo/1/fix");
    revised(&w, n);
    review(&w, &w.bob, n, "approve");
    for rule in [
        json!({"pattern": "main", "required_approvals": 1}),
        json!({"pattern": "main", "required_approvals": 1, "bots_count_as_approvers": true}),
        json!({"pattern": "main", "required_approvals": 1, "dismiss_stale_approvals": false}),
    ] {
        let r = w.api(&w.alice, "POST", "/protections", Some(rule.clone()));
        assert_eq!(r.status, 200, "{}", r.body);
        let a = requirement(&w, n, "approvals").unwrap();
        assert_eq!(a["state"], "unmet", "{rule}: {a}");
        assert!(
            a["reason"]
                .as_str()
                .unwrap()
                .contains("bob approved, but bob is accountable for it, so it doesn't count."),
            "{a}"
        );
    }
    // Someone else's approval counts.
    review(&w, &w.alice, n, "approve");
    assert_eq!(requirement(&w, n, "approvals").unwrap()["state"], "met");
    // Their request for changes blocks as anyone's does.
    review(&w, &w.bob, n, "request_changes");
    assert_eq!(
        requirement(&w, n, "changes_requested").unwrap()["state"],
        "unmet"
    );
}
