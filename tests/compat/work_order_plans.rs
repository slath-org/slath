// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Plans before code: a work order's bot (or a person with write access)
//! submits plan versions, and a person approves one. With `required`,
//! the task token can't push before that, with Git or jj alike. The
//! approved plan's paths become the scope of the facts, and its criteria
//! with a status context join the merge requests' required checks.

use serde_json::{Value, json};
use slath_tests::server::PASSWORD;

use crate::work_orders::{World, claimed_with, events, url_with, wait_revisions};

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
    // An older version names the newest; approving that one works.
    let r = approve(&w, &w.bob, 1);
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["code"], "version", "{}", r.body);
    let newest = r.json()["newest_version"].as_i64().unwrap();
    assert_eq!(newest, 2);
    assert_eq!(approve(&w, &w.bob, 9).status, 404);
    let r = approve(&w, &w.bob, i32::try_from(newest).unwrap());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["approved_by"], "bob");
    let r = approve(&w, &w.bob, 2);
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["code"], "approved", "{}", r.body);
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
    assert_eq!(r.json()["code"], "plan", "{}", r.body);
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
    assert_eq!(r.json()["work_order_plan"], "optional", "{}", r.body);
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

/// Pushes `branch` of `dir` with Git as the task token; the output.
fn git_push(
    git: &slath_tests::server::GitClient,
    dir: &std::path::Path,
    url: &str,
    branch: &str,
) -> std::process::Output {
    git.cmd(dir)
        .args(["push", url, &format!("HEAD:refs/heads/{branch}")])
        .output()
        .unwrap()
}

#[test]
fn conf_agent_18_git_and_jj_agents_push_only_after_approval() {
    let w = World::start();
    let (_, task, git, dir) = claimed_with(&w, json!({"plan": "required"}));
    let url = url_with(&w, &task);
    let p = dir.path();
    git.ok(p, &["switch", "-q", "wo/1/fix"]);
    std::fs::write(p.join("parser"), "fixed\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Fix the parser"]);

    let jj_push = |branch_suffix: &str| {
        let mut out = Vec::new();
        for (version, bin) in crate::jj::jj_binaries() {
            let jj = crate::jj::Jj::new(&version, &bin);
            let d = tempfile::tempdir().unwrap();
            let j = d.path().join("j");
            jj.ok(d.path(), &["git", "clone", &url, j.to_str().unwrap()]);
            jj.ok(&j, &["new", "main", "-m", "Parser tests"]);
            std::fs::write(j.join("tests"), "ok\n").unwrap();
            let mine = format!("wo/1/jj-{}-{branch_suffix}", version.replace(' ', "-"));
            jj.ok(&j, &["bookmark", "create", &mine, "-r", "@"]);
            let r = jj.run(&j, &["git", "push", "--allow-new", "--bookmark", &mine]);
            let r = if String::from_utf8_lossy(&r.stderr).contains("--allow-new") {
                jj.run(&j, &["git", "push", "--bookmark", &mine])
            } else {
                r
            };
            out.push((version, r));
        }
        out
    };

    // Before an approval, every push is refused with what to do.
    let out = git_push(&git, p, &url, "wo/1/fix");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("work order 1 needs an approved plan before it pushes"),
        "{err}"
    );
    assert!(err.contains("/work-orders/1/plans"), "{err}");
    for (version, r) in jj_push("before") {
        assert!(!r.status.success(), "{version}: pushed before approval");
        assert!(
            String::from_utf8_lossy(&r.stderr).contains("needs an approved plan"),
            "{version}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
    }
    // A plan that waits for approval doesn't open the gate.
    assert_eq!(submit(&w, &task, plan(&[], "x")).status, 201);
    assert!(!git_push(&git, p, &url, "wo/1/fix").status.success());

    // Approved: Git and jj push as before.
    assert_eq!(approve(&w, &w.bob, 1).status, 200);
    let out = git_push(&git, p, &url, "wo/1/fix");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for (version, r) in jj_push("after") {
        assert!(
            r.status.success(),
            "{version}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
    }
    let ev = events(&w, 1);
    assert!(
        ev.iter()
            .any(|(a, d, p)| a == "git.push" && d == "denied" && p == "order.plan"),
        "{ev:?}"
    );
    assert!(
        ev.iter()
            .any(|(a, d, p)| a == "git.push" && d == "allowed" && p.is_empty()),
        "{ev:?}"
    );
}

#[test]
fn conf_agent_18_the_approved_plan_sets_scope_facts_and_required_checks() {
    let w = World::start();
    let (_, task, _git, _dir) = claimed_with(&w, json!({"plan": "optional"}));
    let r = w.api(
        &task,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "wo/1/fix", "title": "Fix the parser"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    wait_revisions(&w, n, 1);
    let facts = || {
        w.api(&w.alice, "GET", &format!("/merge-requests/{n}/facts"), None)
            .json()
    };
    let required = || {
        w.api(
            &w.alice,
            "GET",
            &format!("/merge-requests/{n}/mergeability"),
            None,
        )
        .json()["requirements"]
            .to_string()
    };
    // No scope, no plan: nothing to compare with.
    let f = facts();
    assert_eq!(f["outside_scope"], Value::Null, "{f}");
    assert_eq!(f["scope_source"], Value::Null, "{f}");

    // A plan is a claim until approved: it changes nothing.
    assert_eq!(
        submit(&w, &task, plan(&["src/**"], "agent/parser")).status,
        201
    );
    assert_eq!(facts()["outside_scope"], Value::Null);
    assert!(!required().contains("agent/parser"));

    // Approved, its paths are the scope and its criterion a required check.
    assert_eq!(approve(&w, &w.bob, 1).status, 200);
    let f = facts();
    assert_eq!(f["outside_scope"], json!(["wo-1-fix"]), "{f}");
    assert_eq!(f["scope_source"], "plan", "{f}");
    assert!(required().contains("agent/parser"), "{}", required());
    // The merge request's Plan panel: a bar of the criteria by state,
    // then each criterion as a status line: the one with a check waits
    // for it, the one without is only claimed.
    let page =
        w.s.login("alice", PASSWORD)
            .get(&format!("/alice/demo/merge-requests/{n}"))
            .body;
    let (_, panel) = page
        .split_once(r#"id="side-plan""#)
        .unwrap_or_else(|| panic!("no Plan panel: {page}"));
    let panel = panel.split_once("</section>").unwrap().0;
    assert!(panel.contains(r#"class="readiness-bar""#), "{panel}");
    assert!(
        panel.contains("1 waiting") && panel.contains("1 claimed only"),
        "{panel}"
    );
    let line = |text: &str| {
        panel
            .split(r#"<li class="status-line tone-"#)
            .find(|l| l.contains(text))
            .unwrap_or_else(|| panic!("no criterion {text:?}: {panel}"))
            .to_owned()
    };
    let checked = line("The parser accepts every example");
    assert!(checked.starts_with("waiting"), "{checked}");
    assert!(checked.contains("agent/parser: no status yet"), "{checked}");
    let claimed = line("No new warnings");
    assert!(claimed.starts_with("unknown"), "{claimed}");
    assert!(claimed.contains("Claimed only: "), "{claimed}");

    // A newer version waits; the approved one still applies.
    assert_eq!(
        submit(&w, &task, plan(&["wo-1-fix"], "agent/other")).status,
        201
    );
    assert_eq!(facts()["outside_scope"], json!(["wo-1-fix"]));
    let req = required();
    assert!(
        req.contains("agent/parser") && !req.contains("agent/other"),
        "{req}"
    );
    assert_eq!(approve(&w, &w.alice, 2).status, 200);
    assert_eq!(facts()["outside_scope"], json!([]));
    assert!(required().contains("agent/other"));
}
