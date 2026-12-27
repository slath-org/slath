// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The accountable person (REVIEW-21): every merge request has one person
//! who answers for it, whose approval never counts for it. An
//! organization's bot has nobody until a writer takes responsibility, and
//! a handover waits for the new person to accept.

use serde_json::{Value, json};

use crate::work_orders::{World, bot, claimed_with};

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

fn step(w: &World, token: &str, n: i64, step: &str, body: Value) -> slath_tests::http::Resp {
    w.api(
        token,
        "POST",
        &format!("/merge-requests/{n}/accountable/{step}"),
        Some(body),
    )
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
    // The state read names them too.
    let r = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/{order}/state"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let item = r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "accountable_person")
        .cloned()
        .unwrap();
    assert_eq!(item["evidence"], "decided");
    assert_eq!(item["value"]["name"], "bob");
    let theirs = open(&w, &w.agent, "wo/1/other");
    let acc = &mr(&w, &w.alice, theirs)["accountable"];
    assert_eq!(
        (&acc["name"], &acc["how"]),
        (&json!("alice"), &json!("bot_owner"))
    );
    crate::fork_merge_requests::the_list_agrees(&w.s, &w.alice);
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

/// An organization `acme` owned by alice, and its bot `acme-ci` with the
/// write role on alice/demo; the bot's token.
fn org_bot(w: &World) -> String {
    let mut a = w.s.login("alice", slath_tests::server::PASSWORD);
    let r = slath_tests::http::submit(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let t = bot(&w.s, "acme", "acme-ci", "repo:write,mrs:write");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/acme-ci",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    t
}

#[test]
fn conf_review_21_an_org_bots_merge_request_waits_for_someone_to_answer_for_it() {
    let w = World::start();
    let (_, _task, _git, _dir) = claimed_with(&w, json!({}));
    let acme = org_bot(&w);
    let n = open(&w, &acme, "topic");
    revised(&w, n);
    assert_eq!(mr(&w, &w.alice, n)["accountable"], Value::Null);
    let row = requirement(&w, n, "accountable").unwrap();
    assert_eq!(
        (&row["state"], &row["reason"]),
        (&json!("unmet"), &json!("No one is accountable for it."))
    );
    // Nobody can mark it ready, not even the bot.
    for t in [&acme, &w.alice] {
        let r = w.api(
            t,
            "PATCH",
            &format!("/merge-requests/{n}"),
            Some(json!({"draft": false})),
        );
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("take responsibility first"), "{}", r.body);
        assert_eq!(r.json()["code"], "accountable", "{}", r.body);
    }
    // Bots and readers can't take it; a writer can, once.
    assert_eq!(step(&w, &acme, n, "take", json!({})).status, 403);
    assert_eq!(step(&w, &w.carol, n, "take", json!({})).status, 403);
    let r = step(&w, &w.bob, n, "take", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["accountable"]["how"], "taken");
    assert_eq!(step(&w, &w.alice, n, "take", json!({})).status, 409);
    assert_eq!(
        requirement(&w, n, "accountable").unwrap()["reason"],
        "bob took responsibility for it."
    );
    let r = w.api(
        &acme,
        "PATCH",
        &format!("/merge-requests/{n}"),
        Some(json!({"draft": false})),
    );
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(
        w.s.db.query_one(
            "SELECT count(*)::text FROM audit_events WHERE action = 'mr.accountable_take'"
        ),
        "1"
    );
}

#[test]
fn conf_review_21_handovers_need_acceptance_and_are_audited() {
    let w = World::start();
    let (_, _task, _git, _dir) = claimed_with(&w, json!({}));
    let n = open(&w, &w.alice, "topic");
    // Only to a person with write access, and only by the accountable one.
    let r = step(&w, &w.alice, n, "handover", json!({"to": "carol"}));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = step(&w, &w.alice, n, "handover", json!({"to": "agent"}));
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        step(&w, &w.bob, n, "handover", json!({"to": "bob"})).status,
        403
    );
    let r = step(&w, &w.alice, n, "handover", json!({"to": "bob"}));
    assert_eq!(r.status, 200, "{}", r.body);
    let acc = &r.json()["accountable"];
    assert_eq!(
        (&acc["name"], &acc["offered_to"]),
        (&json!("alice"), &json!("bob"))
    );
    crate::fork_merge_requests::the_list_agrees(&w.s, &w.alice);
    // bob hears of it, aimed at him.
    let reader = slath_tests::http::create_token(
        &mut w.s.login("bob", slath_tests::server::PASSWORD),
        "n",
        &["user:read", "repo:read"],
    );
    let start = std::time::Instant::now();
    loop {
        let r =
            w.s.client()
                .api("GET", "/api/v1/notifications", Some(&reader), None);
        assert_eq!(r.status, 200, "{}", r.body);
        if r.json()["items"][0]["reason"] == "assigned" {
            break;
        }
        assert!(
            start.elapsed().as_secs() < 30,
            "no notification: {}",
            r.body
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    // Only bob answers; declining keeps alice.
    assert_eq!(step(&w, &w.carol, n, "accept", json!({})).status, 403);
    assert_eq!(step(&w, &w.alice, n, "accept", json!({})).status, 403);
    let r = step(&w, &w.bob, n, "decline", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["accountable"]["offered_to"], Value::Null);
    assert_eq!(step(&w, &w.bob, n, "accept", json!({})).status, 409);
    // Withdrawn by alice.
    assert_eq!(
        step(&w, &w.alice, n, "handover", json!({"to": "bob"})).status,
        200
    );
    assert_eq!(step(&w, &w.alice, n, "withdraw", json!({})).status, 200);
    // Accepted: bob answers for it, and alice's approval counts now.
    assert_eq!(
        step(&w, &w.alice, n, "handover", json!({"to": "bob"})).status,
        200
    );
    let r = step(&w, &w.bob, n, "accept", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    let acc = &r.json()["accountable"];
    assert_eq!(
        (&acc["name"], &acc["how"]),
        (&json!("bob"), &json!("accepted"))
    );
    assert_eq!(
        step(&w, &w.alice, n, "handover", json!({"to": "bob"})).status,
        403
    );
    let audit = w.s.db.query_one(
        "SELECT string_agg(action, ',' ORDER BY created_at) FROM audit_events
          WHERE action LIKE 'mr.accountable_%'",
    );
    assert_eq!(
        audit,
        "mr.accountable_handover,mr.accountable_decline,mr.accountable_handover,mr.accountable_withdraw,mr.accountable_handover,mr.accountable_accept"
    );
    let timeline = w.s.db.query_one(
        "SELECT string_agg(kind, ',' ORDER BY created_at) FROM timeline_events
          WHERE kind LIKE 'accountable_%'",
    );
    assert_eq!(
        timeline,
        "accountable_offered,accountable_declined,accountable_offered,accountable_withdrawn,accountable_offered,accountable_accepted"
    );
    // The conversation tells it in words.
    let page =
        w.s.login("carol", slath_tests::server::PASSWORD)
            .get(&format!("/alice/demo/merge-requests/{n}"))
            .body;
    for said in [
        "offered responsibility for this merge request to bob",
        "declined responsibility for this merge request",
        "withdrew the offer to bob",
        "accepted responsibility for this merge request from alice",
    ] {
        assert!(page.contains(said), "{said}");
    }
}
