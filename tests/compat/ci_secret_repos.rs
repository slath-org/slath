// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which repositories get a secret of their organization.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::ci_values::call;
use crate::work_orders::{World, token};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n\
    ci_repositories_per_secret = 2\n";
const SECRETS: &str = "/api/v1/orgs/acme/ci/secrets";
const WORKFLOW: &str = "on: push\njobs:\n  a:\n    runs-on: linux\n    steps: \
    [{run: x, env: {A: \"${{ secrets.KEY }}\"}}]\n";

/// Alice's token, who owns `acme`. Its repositories are `demo`, moved there
/// from alice, `one`, and `two`.
pub(crate) fn acme(w: &World) -> String {
    let alice = token(&w.s, "alice", &["repo:write", "user:write"]);
    let made = Some(json!({"name": "acme"}));
    let r = call(w, &alice, "POST", "/api/v1/orgs", made);
    assert_eq!(r.status, 201, "{}", r.body);
    for name in ["one", "two"] {
        let body = Some(json!({"namespace": "acme", "name": name, "visibility": "private"}));
        let r = call(w, &alice, "POST", "/api/v1/repos", body);
        assert_eq!(r.status, 201, "{}", r.body);
    }
    alice
}

/// Moves `demo` to the organization, or back to alice.
pub(crate) fn move_demo(w: &World, to: &str) {
    w.s.db.execute(&format!(
        "UPDATE repositories SET namespace_id = (SELECT id FROM namespaces WHERE name = '{to}')
         WHERE name = 'demo'"
    ));
}

fn set(w: &World, who: &str, name: &str, body: Value) -> u16 {
    let path = format!("{SECRETS}/{name}");
    call(w, who, "PUT", &path, Some(body)).status
}

/// The choice for each secret, as the API tells it.
fn choices(w: &World, who: &str) -> Value {
    let r = call(w, who, "GET", SECRETS, None);
    assert_eq!(r.status, 200, "{}", r.body);
    let secrets = r.json();
    let all = secrets.as_array().unwrap().iter();
    all.map(|s| json!([s["name"], s["repositories"]])).collect()
}

#[test]
fn conf_ci_26_only_the_chosen_repositories_get_a_secret() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    // What the same job gets now.
    let secrets = || {
        settled(&w.s);
        w.s.db
            .execute("UPDATE ci_jobs SET state = 'queued', runner_id = NULL, started_at = NULL");
        next(&w.s, &runner)["secrets"].clone()
    };
    let (nothing, key) = (json!({}), json!({"KEY": "x-1"}));
    let alice = acme(&w);
    move_demo(&w, "acme");

    let body = json!({"value": "x-1", "repositories": ["one"]});
    assert_eq!(set(&w, &alice, "KEY", body), 204);
    assert_eq!(secrets(), nothing, "not chosen");
    // The value isn't needed again.
    let both = json!({"repositories": ["Demo", "one"]});
    assert_eq!(set(&w, &alice, "KEY", both), 204);
    assert_eq!(secrets(), key, "chosen");
    // A new value and a new name keep the choice.
    assert_eq!(set(&w, &alice, "KEY", json!({"value": "x-2"})), 204);
    w.s.db
        .execute("UPDATE repositories SET name = 'renamed' WHERE name = 'demo'");
    assert_eq!(secrets(), json!({"KEY": "x-2"}), "chosen before");
    assert_eq!(choices(&w, &alice), json!([["KEY", ["one", "renamed"]]]));
    w.s.db
        .execute("UPDATE repositories SET name = 'demo' WHERE name = 'renamed'");

    // Whoever leaves has lost it, even after coming back.
    move_demo(&w, "alice");
    assert_eq!(secrets(), nothing, "left");
    move_demo(&w, "acme");
    assert_eq!(secrets(), nothing, "came back");
    assert_eq!(choices(&w, &alice), json!([["KEY", ["one"]]]));

    // All includes those that come later.
    move_demo(&w, "alice");
    let all = json!({"value": "x-1", "repositories": "all"});
    assert_eq!(set(&w, &alice, "KEY", all), 204);
    assert_eq!(secrets(), nothing, "not of acme");
    move_demo(&w, "acme");
    assert_eq!(secrets(), key, "all");
    assert_eq!(choices(&w, &alice), json!([["KEY", "all"]]));
    // The last one can be taken away too.
    assert_eq!(set(&w, &alice, "KEY", json!({"repositories": []})), 204);
    assert_eq!(secrets(), nothing, "none");

    let audited =
        "SELECT string_agg(concat_ws(' ', data->>'all', data->>'added', data->>'removed'),
                       '; ' ORDER BY created_at, id)
                   FROM audit_events WHERE action = 'ci.secret_repositories'";
    let said = "false [\"one\"] []; false [\"demo\"] []; true [] [\"one\"]; false [] []";
    assert_eq!(w.s.db.query_one(audited), said);
}

#[test]
fn conf_ci_26_a_new_secret_needs_a_choice() {
    let w = World::start_with(CONFIG);
    let alice = acme(&w);
    for (body, code, field) in [
        (json!({"value": "x"}), "required", "repositories"),
        (
            json!({"value": "x", "repositories": []}),
            "required",
            "repositories",
        ),
        (
            json!({"value": "x", "repositories": "some"}),
            "invalid",
            "repositories",
        ),
        (
            json!({"value": "x", "repositories": ["demo"]}),
            "unknown",
            "repositories",
        ),
        (
            json!({"value": "x", "repositories": ["one", "two", "x"]}),
            "too_many",
            "repositories",
        ),
        (json!({"repositories": ["one"]}), "required", "value"),
        (
            json!({"value": "", "repositories": ["one"]}),
            "required",
            "value",
        ),
    ] {
        let path = format!("{SECRETS}/KEY");
        let r = call(&w, &alice, "PUT", &path, Some(body.clone()));
        let error = &r.json()["errors"][0];
        assert_eq!(
            (r.status, &error["code"]),
            (422, &json!(code)),
            "{body}: {}",
            r.body
        );
        assert_eq!(error["field"], field, "{body}: {}", r.body);
    }
    assert_eq!(choices(&w, &alice), json!([]));
    // A repository has nothing to choose.
    let path = "/api/v1/repos/acme/one/ci/secrets/KEY";
    let body = json!({"value": "x", "repositories": "all"});
    assert_eq!(call(&w, &alice, "PUT", path, Some(body)).status, 422);

    // Only owners see the choice or change it.
    let body = json!({"value": "x", "repositories": ["one"]});
    assert_eq!(set(&w, &alice, "KEY", body.clone()), 204);
    let bob = token(&w.s, "bob", &["repo:write", "user:write"]);
    for member in [false, true] {
        if member {
            w.s.db.execute(
                "INSERT INTO org_members (org_id, user_id, role) SELECT o.id, u.id, 'member'
                 FROM organizations o, users u JOIN namespaces n ON n.id = u.namespace_id
                 WHERE n.name = 'bob'",
            );
        }
        let read = call(&w, &bob, "GET", SECRETS, None).status;
        assert!(matches!(read, 403 | 404), "{read}");
        let write = set(&w, &bob, "KEY", body.clone());
        assert!(matches!(write, 403 | 404), "{write}");
    }
}
