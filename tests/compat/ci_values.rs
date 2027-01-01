// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Secrets and variables of CI: who sets them, and which jobs get them.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_mr_runs::open_from_fork;
use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::work_orders::{World, token};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n\
    ci_values_per_owner = 4\nci_variable_bytes = \"1KiB\"\n";

const DEMO: &str = "/api/v1/repos/alice/demo/ci";
const ACME: &str = "/api/v1/orgs/acme/ci";

pub(crate) fn call(w: &World, who: &str, method: &str, path: &str, body: Option<Value>) -> Resp {
    w.s.client().api(method, path, Some(who), body.as_ref())
}

fn set(w: &World, who: &str, path: &str, value: &str) {
    let r = call(w, who, "PUT", path, Some(json!({"value": value})));
    assert_eq!(r.status, 204, "{path}: {}", r.body);
}

/// What's in a context of a task.
fn vars(task: &Value) -> Value {
    task["contexts"]["vars"].clone()
}

const NAMING: &str = "\
on: push
env: {A: \"${{ secrets.OF_WORKFLOW }}\"}
jobs:
  names:
    runs-on: linux
    steps: [{run: x, env: {B: \"${{ secrets.of_step }}${{ secrets.MISSING }}\"}}]
  computes:
    needs: names
    if: always()
    runs-on: linux
    steps: [{run: x, env: {B: \"${{ secrets[vars.WHICH] }}\"}}]
";

#[test]
fn conf_ci_03_a_job_gets_the_secrets_it_names() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    for name in ["OF_WORKFLOW", "OF_STEP", "UNUSED"] {
        let path = format!("{DEMO}/secrets/{name}");
        set(&w, &w.alice, &path, "old");
        set(&w, &w.alice, &path, &format!("it's {name}"));
    }
    set(&w, &w.alice, &format!("{DEMO}/variables/WHICH"), "UNUSED");
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), NAMING);
    let task = next(&w.s, &runner);
    let named = json!({"OF_WORKFLOW": "it's OF_WORKFLOW", "OF_STEP": "it's OF_STEP"});
    assert_eq!(task["secrets"], named);
    assert_eq!(vars(&task), json!({"WHICH": "UNUSED"}));
    // They aren't kept with the run.
    let kept = "SELECT (SELECT string_agg(payload::text, '') FROM ci_jobs)
                    || (SELECT string_agg(contexts::text, '') FROM workflow_runs)";
    assert!(!w.s.db.query_one(kept).contains("it's"));

    // A secret that can't be decrypted isn't just missing.
    w.s.db
        .execute("UPDATE ci_secrets SET value_enc = '\\x01' WHERE name = 'OF_WORKFLOW'");
    let end = crate::ci_reports::end("success");
    crate::ci_reports::report(&w.s, &runner, &task, &end);
    settled(&w.s);
    assert_eq!(next(&w.s, &runner), Value::Null);
    let ended = "SELECT state || ': ' || message FROM ci_jobs WHERE key = 'computes'";
    let why = "error: The secret OF_WORKFLOW can’t be read. Set it again.";
    assert_eq!(w.s.db.query_one(ended), why);
}

#[test]
fn conf_ci_03_external_jobs_get_no_secrets_and_only_exposed_variables() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    set(&w, &w.alice, &format!("{DEMO}/secrets/KEY"), "it's secret");
    set(
        &w,
        &w.alice,
        &format!("{DEMO}/variables/INSIDE"),
        "it's inside",
    );
    let open = json!({"value": "for all", "expose_to_external": true});
    let path = format!("{DEMO}/variables/OPEN");
    assert_eq!(call(&w, &w.alice, "PUT", &path, Some(open)).status, 204);
    let workflow = "on: pull_request\njobs:\n  a:\n    runs-on: linux\n    steps: \
        [{run: x, env: {A: \"${{ secrets.KEY }}${{ vars.INSIDE }}\"}}]\n";
    open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
    assert_eq!(w.api(&w.bob, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    let task = next(&w.s, &runner);
    assert_eq!(task["trust"], "external", "{task}");
    assert_eq!(task["secrets"], json!({}));
    assert_eq!(vars(&task), json!({"OPEN": "for all"}));
    assert!(!task.to_string().contains("it's"));
}

#[test]
fn conf_sec_06_nobody_reads_a_ci_secret_again() {
    let w = World::start_with(CONFIG);
    let path = format!("{DEMO}/secrets/KEY");
    set(&w, &w.alice, &path, "it's secret");
    let r = call(&w, &w.alice, "GET", &format!("{DEMO}/secrets"), None);
    assert_eq!((r.status, &r.json()[0]["name"]), (200, &json!("KEY")));
    assert!(!r.body.contains("it's"), "{}", r.body);
    assert_eq!(call(&w, &w.alice, "GET", &path, None).status, 405);
    let all = "SELECT string_agg(s::text, '') || encode(string_agg(value_enc, ''), 'escape')
               FROM ci_secrets s";
    assert!(!w.s.db.query_one(all).contains("it's"));
    let audited = "SELECT string_agg(action || data::text, ' ') FROM audit_events
                   WHERE action LIKE 'ci.%'";
    assert_eq!(
        w.s.db.query_one(audited),
        "ci.secret_set{\"name\": \"KEY\"}"
    );

    assert_eq!(call(&w, &w.alice, "DELETE", &path, None).status, 204);
    assert_eq!(call(&w, &w.alice, "DELETE", &path, None).status, 404);
}

#[test]
fn conf_ci_03_only_admins_see_and_set_secrets_and_variables() {
    let w = World::start_with(CONFIG);
    let dave = token(&w.s, "dave", &["repo:write", "user:write"]);
    let reads = token(&w.s, "alice", &["repo:read"]);
    let good = json!({"value": "x"});
    for many in ["secrets", "variables"] {
        let (list, one) = (format!("{DEMO}/{many}"), format!("{DEMO}/{many}/KEY"));
        for (who, status) in [(&w.bob, 403), (&w.carol, 403), (&reads, 403), (&dave, 404)] {
            assert_eq!(call(&w, who, "GET", &list, None).status, status);
            // The answer is the same whatever the body is.
            for body in [good.clone(), json!({"valeu": 1})] {
                assert_eq!(call(&w, who, "PUT", &one, Some(body)).status, status);
            }
            assert_eq!(call(&w, who, "DELETE", &one, None).status, status);
        }
        assert_eq!(w.s.client().api("GET", &list, None, None).status, 401);

        for (name, value) in [
            ("lower", "x".to_owned()),
            ("1ST", "x".to_owned()),
            ("A-B", "x".to_owned()),
            (&"A".repeat(65), "x".to_owned()),
            ("GITHUB_TOKEN", "x".to_owned()),
            ("SLATH_X", "x".to_owned()),
            ("KEY", "x".repeat(48 * 1024 + 1)),
            ("KEY", "a\0b".to_owned()),
        ] {
            let path = format!("{DEMO}/{many}/{name}");
            let r = call(&w, &w.alice, "PUT", &path, Some(json!({"value": value})));
            assert_eq!(r.status, 422, "{name}: {}", r.body);
        }
        for name in ["A", "B", "C", "D", "A"] {
            set(&w, &w.alice, &format!("{DEMO}/{many}/{name}"), "x");
        }
        let r = call(&w, &w.alice, "PUT", &one, Some(good.clone()));
        assert_eq!(r.status, 422, "a fifth one: {}", r.body);
    }
    let empty = Some(json!({"value": ""}));
    let secret = format!("{DEMO}/secrets/A");
    assert_eq!(
        call(&w, &w.alice, "PUT", &secret, empty.clone()).status,
        422
    );
    let variable = format!("{DEMO}/variables/A");
    assert_eq!(call(&w, &w.alice, "PUT", &variable, empty).status, 204);
}

#[test]
fn conf_ci_03_a_repository_comes_before_its_organization() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let alice = token(&w.s, "alice", &["repo:write", "user:write"]);
    let r = call(
        &w,
        &alice,
        "POST",
        "/api/v1/orgs",
        Some(json!({"name": "acme"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let bob = token(&w.s, "bob", &["repo:write", "user:write"]);
    for many in ["secrets", "variables"] {
        let path = format!("{ACME}/{many}");
        assert!(matches!(
            call(&w, &bob, "GET", &path, None).status,
            403 | 404
        ));
        for name in ["OURS", "BOTH"] {
            let mut body = json!({"value": "of acme"});
            if many == "secrets" {
                body["repositories"] = json!("all");
            }
            let path = format!("{path}/{name}");
            assert_eq!(call(&w, &alice, "PUT", &path, Some(body)).status, 204);
        }
        assert_eq!(
            call(&w, &alice, "GET", &path, None).json()[1]["name"],
            "OURS"
        );
        set(&w, &alice, &format!("{DEMO}/{many}/BOTH"), "of demo");
    }
    let runner = register(&w, &json!({}));
    let workflow = "on: push\njobs:\n  a:\n    runs-on: linux\n    steps: \
        [{run: x, env: {A: \"${{ secrets.OURS }}${{ secrets.BOTH }}\"}}]\n";
    let dir = tmp.path().join("work");
    push(&w, &git, &dir, workflow);
    let task = next(&w.s, &runner);
    assert_eq!(
        task["secrets"],
        json!({"BOTH": "of demo"}),
        "alice isn't acme"
    );
    assert_eq!(vars(&task), json!({"BOTH": "of demo"}));

    // The same repository, now of the organization.
    w.s.db.execute(
        "UPDATE repositories SET namespace_id =
             (SELECT namespace_id FROM organizations LIMIT 1) WHERE name = 'demo'",
    );
    let id = "SELECT id::text FROM repositories WHERE name = 'demo'";
    let id = w.s.db.query_one(id);
    w.s.db
        .execute("UPDATE ci_jobs SET state = 'queued', runner_id = NULL, started_at = NULL");
    let task = next(&w.s, &runner);
    let both = json!({"BOTH": "of demo", "OURS": "of acme"});
    assert_eq!(task["secrets"], both, "{id}");
}
