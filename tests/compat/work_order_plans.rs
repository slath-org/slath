// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Plans before code: a work order's bot (or a person with write access)
//! submits plan versions, and a person approves one.

use serde_json::{Value, json};

use crate::work_orders::{World, claimed_with, events};

fn plan(paths: &[&str], context: &str) -> Value {
    json!({
        "approach": "Rewrite the tokenizer, then the parser on top.",
        "paths": paths,
        "tests": ["tests/parser/**"],
        "criteria": [
            {"text": "The parser accepts every example", "context": context},
            {"text": "No new warnings"},
        ],
        "questions": "Keep the old error messages?",
    })
}

fn submit(w: &World, token: &str, body: Value) -> slath_tests::http::Resp {
    w.api(token, "POST", "/work-orders/1/plans", Some(body))
}

fn approve(w: &World, token: &str, version: i32) -> slath_tests::http::Resp {
    w.api(
        token,
        "POST",
        &format!("/work-orders/1/plans/{version}/approve"),
        None,
    )
}

fn timeline(w: &World) -> String {
    w.s.db.query_one(
        "SELECT coalesce(string_agg(kind || ' v' || (data->>'version'), ',' ORDER BY created_at), '')
           FROM timeline_events WHERE kind LIKE 'plan_%'",
    )
}

#[test]
fn conf_agent_18_plans_are_versioned_and_only_people_approve_them() {
    let w = World::start();
    let (claimer, task, _git, _dir) =
        claimed_with(&w, json!({"plan": "required", "scope": ["src/**"]}));
    let order = w.api(&w.alice, "GET", "/work-orders/1", None).json();
    assert_eq!(order["plan"], "required", "{order}");
    assert_eq!(order["approved_plan"], Value::Null, "{order}");

    // The bot's plan: a claim, labeled with its origin.
    let r = submit(&w, &task, plan(&["src/parser/**"], "agent/parser"));
    assert_eq!(r.status, 201, "{}", r.body);
    let v1 = r.json();
    assert_eq!(v1["version"], 1);
    assert_eq!(v1["author"], "claimer");
    assert_eq!(v1["origin"], "bot");
    assert_eq!(v1["untrusted_content"], true);
    assert_eq!(v1["criteria"][0]["context"], "agent/parser");
    assert_eq!(v1["approved_by"], Value::Null);

    // Refused: paths outside the order's scope, secrets, and orders that
    // ask for no plan.
    let r = submit(&w, &task, plan(&["src/**", "Cargo.toml"], "x"));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("/paths/1"), "{}", r.body);
    assert!(r.body.contains("outside_scope"), "{}", r.body);
    let secret = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let mut leaky = plan(&["src/**"], "x");
    leaky["criteria"][1]["text"] = json!(format!("Token {secret} works"));
    let r = submit(&w, &task, leaky);
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("/criteria/1/text"), "{}", r.body);
    assert!(!r.body.contains(&secret), "{}", r.body);
    assert_eq!(
        w.s.db
            .query_one("SELECT count(*)::text FROM work_order_plans t WHERE t::text LIKE '%ghp_%'"),
        "0"
    );
    let r = submit(&w, &task, json!({"approach": "x", "steps": []}));
    assert_eq!(r.status, 422, "{}", r.body);

    // Bots never approve, whatever their role or credential; readers
    // don't either.
    for (who, token) in [("task token", &task), ("bot token", &w.agent)] {
        let r = approve(&w, token, 1);
        assert_eq!(r.status, 403, "{who}: {}", r.body);
    }
    let r = approve(&w, &claimer, 1);
    assert!(matches!(r.status, 403 | 404), "claim token: {}", r.body);
    let r = approve(&w, &w.carol, 1);
    assert_eq!(r.status, 403, "{}", r.body);

    // A person can write a version too; only the newest can be approved.
    let r = submit(&w, &w.bob, plan(&["src/**"], "agent/tests"));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["origin"], "writer");
    assert_eq!(approve(&w, &w.bob, 1).status, 409);
    assert_eq!(approve(&w, &w.bob, 9).status, 404);
    let r = approve(&w, &w.bob, 2);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["approved_by"], "bob");
    assert_eq!(approve(&w, &w.bob, 2).status, 409);
    let order = w.api(&w.alice, "GET", "/work-orders/1", None).json();
    assert_eq!(order["approved_plan"], 2, "{order}");

    // A newer version waits for its approval; the approved one applies.
    let r = submit(&w, &task, plan(&["src/parser/**"], "agent/parser"));
    assert_eq!(r.status, 201, "{}", r.body);
    let order = w.api(&w.alice, "GET", "/work-orders/1", None).json();
    assert_eq!(order["approved_plan"], 2, "{order}");

    // The order's readers see every version; the record is complete.
    let list = w.api(&w.carol, "GET", "/work-orders/1/plans", None).json();
    let versions: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["version"].as_i64().unwrap())
        .collect();
    assert_eq!(versions, [1, 2, 3], "{list}");
    assert_eq!(
        timeline(&w),
        "plan_submitted v1,plan_submitted v2,plan_approved v2,plan_submitted v3"
    );
    let ev = events(&w, 1);
    for want in [
        ("POST /work-orders/{number}/plans", "allowed", ""),
        ("work_order.plan", "allowed", ""),
        ("work_order.plan_approve", "allowed", ""),
    ] {
        assert!(
            ev.iter()
                .any(|(a, d, p)| (a.as_str(), d.as_str(), p.as_str()) == want),
            "{want:?} in {ev:?}"
        );
    }
    assert_eq!(
        w.s.db.query_one(
            "SELECT count(*)::text FROM audit_events WHERE action = 'work_order.plan_approve'"
        ),
        "1"
    );
}

#[test]
fn conf_agent_18_orders_without_a_plan_refuse_one_and_follow_the_repository() {
    let w = World::start();
    // The repository's default applies to new orders; none by default.
    let r = w.delegate(&w.bob, json!({}));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["plan"], "none");
    let r = submit(&w, &w.bob, plan(&[], "x"));
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(
        w.api(&w.alice, "POST", "/work-orders/1/stop", None).status,
        200
    );

    let r = w.s.client().api(
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(&w.alice),
        Some(&json!({"work_order_plan": "optional"})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.s.client().api(
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(&w.alice),
        Some(&json!({"work_order_plan": "always"})),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w.delegate(&w.bob, json!({}));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["plan"], "optional");
    // Optional: a plan is welcome, but nothing waits for it.
    let r = w.api(&w.bob, "POST", "/work-orders/2/plans", Some(plan(&[], "x")));
    assert_eq!(r.status, 201, "{}", r.body);
}
