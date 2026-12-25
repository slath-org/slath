// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admins decide which runners get jobs, and which jobs those are.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
use crate::ci_runs::settled;
use crate::ci_tasks::{name, next, push, register};
use crate::work_orders::{World, token};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const RUNNERS: &str = "/ci/runners";

const TWO: &str = "\
on: push
jobs:
  a: {runs-on: linux, steps: [{run: a}]}
  b: {runs-on: linux, steps: [{run: b}]}
";

fn list(w: &World) -> Vec<Value> {
    let r = w.api(&w.alice, "GET", RUNNERS, None);
    assert_eq!(r.status, 200, "{}", r.body);
    r.json().as_array().unwrap().clone()
}

/// The path of the runner with a name.
fn path(w: &World, name: &str) -> String {
    let all = list(w);
    let found = all.iter().find(|runner| runner["name"] == name).unwrap();
    format!("{RUNNERS}/{}", found["id"].as_str().unwrap())
}

fn change(w: &World, name: &str, body: Value) -> Resp {
    w.api(&w.alice, "PATCH", &path(w, name), Some(body))
}

#[test]
fn conf_ci_03_a_disabled_runner_finishes_its_jobs_and_gets_no_more() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"name": "one", "version": "0.1.0"}));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let a = next(&w.s, &runner);
    let [ref shown] = list(&w)[..] else {
        panic!("one runner")
    };
    let said = |field: &str| shown[field].clone();
    let state = (said("is_online"), said("running_jobs"), said("disabled"));
    assert_eq!(state, (json!(true), json!(1), json!(false)));
    let r = change(&w, "one", json!({"disabled": true}));
    assert_eq!((r.status, &r.json()["disabled"]), (200, &json!(true)));
    assert_eq!(next(&w.s, &runner), Value::Null);
    report(&w.s, &runner, &a, &end("success"));
    settled(&w.s);
    let ended = "SELECT string_agg(key || ' ' || state, ', ' ORDER BY key) FROM ci_jobs";
    assert_eq!(w.s.db.query_one(ended), "a success, b queued");
    assert_eq!(change(&w, "one", json!({"disabled": false})).status, 200);
    assert_eq!(name(&next(&w.s, &runner)), "b");
}

#[test]
fn conf_ci_03_a_removed_runner_is_locked_out_with_its_jobs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"name": "one"}));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let (a, b) = (next(&w.s, &runner), next(&w.s, &runner));
    let started = json!([{"step": 0, "state": {"running": {"started_ms": 1}}}]);
    report(&w.s, &runner, &a, &json!({"from": 0, "steps": started}));
    let one = path(&w, "one");
    assert_eq!(w.api(&w.alice, "DELETE", &one, None).status, 204);
    assert_eq!(w.api(&w.alice, "DELETE", &one, None).status, 404);
    assert!(list(&w).is_empty());
    settled(&w.s);
    let jobs = "SELECT string_agg(concat_ws(' ', key, state, message), ', ' ORDER BY key)
                FROM ci_jobs";
    let after = "a error The runner was removed., b queued";
    assert_eq!(w.s.db.query_one(jobs), after);
    let next_task = json!({"version": "1", "free": 1});
    let r = crate::ci_runners::call(&w.s, "/api/runner/v1/tasks/next", Some(&runner), &next_task);
    assert_eq!(r.status, 401, "{}", r.body);
    // The tokens of its jobs have ended, too.
    for task in [&a, &b] {
        let token = task["token"].as_str().unwrap();
        assert_eq!(w.api(token, "GET", "/commits", None).status, 401);
    }
    let other = register(&w, &json!({"name": "two"}));
    assert_eq!(name(&next(&w.s, &other)), "b");
}

#[test]
fn conf_ci_03_external_jobs_go_only_where_an_admin_wants_them() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let boxed = register(&w, &json!({"name": "boxed"}));
    register(&w, &json!({"name": "bare", "mode": "host"}));
    let accept = || json!({"accept_external_jobs": true});
    let r = change(&w, "bare", accept());
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("host_mode"), "{}", r.body);
    let workflow = "on: pull_request\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";
    open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
    assert_eq!(w.api(&w.bob, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    assert_eq!(next(&w.s, &boxed), Value::Null);
    let r = change(&w, "boxed", accept());
    assert_eq!(
        (r.status, &r.json()["accept_external_jobs"]),
        (200, &json!(true))
    );
    assert_eq!(next(&w.s, &boxed)["trust"], "external");
}

#[test]
fn conf_ci_03_only_admins_see_and_change_runners() {
    let w = World::start_with(CONFIG);
    register(&w, &json!({"name": "one", "version": "0.1.0"}));
    register(&w, &json!({"name": "two", "version": "999.0.0"}));
    let outdated: Vec<Value> = list(&w).iter().map(|r| r["is_outdated"].clone()).collect();
    assert_eq!(outdated, [json!(true), json!(false)]);
    let one = path(&w, "one");
    let dave = token(&w.s, "dave", &["repo:write"]);
    for (who, status) in [
        (&w.bob, 403),
        (&w.carol, 403),
        (&w.agent, 403),
        (&dave, 404),
    ] {
        assert_eq!(w.api(who, "GET", RUNNERS, None).status, status);
        for body in [json!({"disabled": true}), json!({"disabld": 1})] {
            assert_eq!(w.api(who, "PATCH", &one, Some(body)).status, status);
        }
        assert_eq!(w.api(who, "DELETE", &one, None).status, status);
    }
    // A runner of one place isn't found in another.
    w.s.create_user("boss", slath_tests::server::PASSWORD, true);
    let site = token(&w.s, "boss", &["admin"]);
    let elsewhere = format!("/api/v1/admin{one}");
    let mut c = w.s.client();
    assert_eq!(c.api("DELETE", &elsewhere, Some(&site), None).status, 404);
    let r = c.api("GET", "/api/v1/admin/ci/runners", Some(&site), None);
    assert_eq!((r.status, r.json()), (200, json!([])));
    assert_eq!(list(&w).len(), 2);
    assert_eq!(change(&w, "one", json!({"disabld": true})).status, 422);
    assert_eq!(change(&w, "one", json!({"disabled": true})).status, 200);
    assert_eq!(change(&w, "one", json!({"disabled": true})).status, 200);
    let audited = "SELECT count(*)::text FROM audit_events WHERE action = 'runner.update'";
    assert_eq!(
        w.s.db.query_one(audited),
        "1",
        "the second one changed nothing"
    );
}
