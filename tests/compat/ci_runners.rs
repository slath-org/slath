// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runners: registering, and what their credentials are good for.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::TestServer;

use crate::work_orders::{World, token};

pub(crate) const REGISTER: &str = "/api/runner/v1/register";
const BOB: &str = "namespace_id = (SELECT id FROM namespaces WHERE name = 'bob')";
pub(crate) const DEMO: &str = "/api/v1/repos/alice/demo/ci/runners/registration-token";

/// Calls the runner API with version 1 of the protocol.
pub(crate) fn call(s: &TestServer, path: &str, credential: Option<&str>, body: &Value) -> Resp {
    let version = [("slath-runner-protocol", "1")];
    s.client()
        .api_with("POST", path, credential, Some(body), &version)
}

pub(crate) fn runner(token: &str) -> Value {
    json!({
        "token": token, "name": "build-1", "version": "0.5.0", "os": "linux", "arch": "x86_64",
        "labels": ["linux", "ubuntu-24.04"], "mode": "container",
    })
}

/// A registration token that `who` makes at `path`.
pub(crate) fn registration(s: &TestServer, who: &str, path: &str) -> String {
    let r = s.client().api("POST", path, Some(who), None);
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let token = r.json()["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("slath_reg_"));
    token
}

fn count(s: &TestServer, what: &str) -> String {
    s.db.query_one(&format!("SELECT count(*)::text FROM {what}"))
}

#[test]
fn conf_ci_02_a_registration_token_makes_one_runner() {
    let w = World::start();
    let token = registration(&w.s, &w.alice, DEMO);
    // Mistakes don't use it up.
    for (field, value) in [
        ("name", json!(" ")),
        ("labels", json!([])),
        ("labels", json!(["with space"])),
        ("labels", json!(vec!["x"; 51])),
        ("os", json!("a\nb")),
    ] {
        let mut request = runner(&token);
        request[field] = value;
        let r = call(&w.s, REGISTER, None, &request);
        assert_eq!(r.status, 422, "{field}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], field);
        assert_eq!(r.header("slath-runner-protocol"), Some("1"));
    }
    assert_eq!(count(&w.s, "runners"), "0");

    let r = call(&w.s, REGISTER, None, &runner(&token));
    assert_eq!(r.status, 200, "{}", r.body);
    let credential = r.json()["credential"].as_str().unwrap().to_owned();
    assert!(credential.starts_with("slath_rnr_"));
    let stored = w.s.db.query_one(
        "SELECT concat_ws(' ', r.name, r.mode, r.is_ephemeral, r.accepts_external, p.name)
         FROM runners r JOIN repositories p ON p.id = r.repo_id",
    );
    assert_eq!(stored, "build-1 container f f demo");

    let again = call(&w.s, REGISTER, None, &runner(&token));
    assert_eq!(again.status, 401, "{}", again.body);
    assert_eq!(count(&w.s, "runners"), "1");
    // Neither is readable in the database.
    for secret in [&token, &credential] {
        for table in ["runners", "runner_registrations", "audit_events"] {
            let found = count(&w.s, &format!("{table} t WHERE t::text LIKE '%{secret}%'"));
            assert_eq!(found, "0", "{table}");
        }
    }
    let audited = "SELECT string_agg(action, ' ' ORDER BY created_at) FROM audit_events
                   WHERE action LIKE 'runner.%'";
    let audited = w.s.db.query_one(audited);
    assert_eq!(audited, "runner.token_create runner.register");
}

#[test]
fn conf_ci_03_a_token_can_allow_code_from_outside() {
    let w = World::start();
    let make = |who: &str, body: Value| w.s.client().api("POST", DEMO, Some(who), Some(&body));
    let allow = || json!({"accept_external_jobs": true});
    for (mode, expected) in [("container", "true"), ("host", "false")] {
        let r = make(&w.alice, allow());
        assert_eq!(r.status, 201, "{}", r.body);
        let mut request = runner(r.json()["token"].as_str().unwrap());
        (request["name"], request["mode"]) = (json!(mode), json!(mode));
        assert_eq!(call(&w.s, REGISTER, None, &request).status, 200);
        let accepts = format!("SELECT accepts_external::text FROM runners WHERE name = '{mode}'");
        assert_eq!(w.s.db.query_one(&accepts), expected, "{mode}");
    }
    assert_eq!(make(&w.alice, json!({"accept_external": true})).status, 422);
    // Who may not make one learns nothing about the body.
    for body in [allow(), json!({"accept_external": true})] {
        assert_eq!(make(&w.bob, body).status, 403);
    }
    let made = w.s.db.query_one(
        "SELECT string_agg(data::text, ' ') FROM audit_events WHERE action = 'runner.token_create'",
    );
    assert_eq!(made.matches("accepts_external").count(), 2, "{made}");
}

#[test]
fn conf_ci_22_a_runner_tells_how_it_is_set_up() {
    let w = World::start();
    let token = registration(&w.s, &w.alice, DEMO);
    let r = call(&w.s, REGISTER, None, &runner(&token)).json();
    let credential = r["credential"].as_str().unwrap();
    let list = || w.api(&w.alice, "GET", "/ci/runners", None).json()[0].clone();
    let before = list();
    assert_eq!(before["max_jobs"], Value::Null);
    assert_eq!(before["checks"], json!([]));

    let tell = |path: &str, body: &Value| {
        let path = format!("/api/runner/v1/{path}");
        assert_eq!(call(&w.s, &path, None, body).status, 401);
        call(&w.s, &path, Some(credential), body).status
    };
    let about = json!({"version": "0.5.0", "jobs": 4, "containers": {
        "engine": "Podman", "version": "6.2.0", "is_rootless": true,
        "image": "docker.io/library/debian:13", "memory_bytes": 4_294_967_296_u64,
        "cpu_millis": 2000, "processes": 4096, "disk_bytes": 21_474_836_480_u64,
        "may_change_users": false,
        "may_build_images": false,
    }});
    assert_eq!(tell("about", &about), 200);
    let checks = json!([
        {"code": "engine.works", "status": "ok"},
        {"code": "disk.low", "status": "warn"},
    ]);
    assert_eq!(tell("checks", &json!({"checks": checks})), 200);
    let after = list();
    assert_eq!((&after["max_jobs"], &after["checks"]), (&json!(4), &checks));
    assert_eq!(after["containers"]["engine_version"], "6.2.0");
    assert_eq!(after["containers"]["disk_bytes"], 21_474_836_480_u64);
    assert!(after["checked_at"].is_string());

    // What can't be true changes nothing.
    for (path, field, value) in [
        ("about", "/jobs", json!(0)),
        ("about", "/version", json!("a\nb")),
        ("about", "/containers/image", json!("x".repeat(301))),
        ("checks", "/checks/0/code", json!("<b>")),
        ("checks", "/checks", json!(vec![checks[0].clone(); 51])),
    ] {
        let mut body = match path {
            "about" => about.clone(),
            _ => json!({"checks": checks}),
        };
        *body.pointer_mut(field).unwrap() = value;
        assert_eq!(tell(path, &body), 422, "{field}");
    }
    let same = list();
    assert_eq!(same["containers"], after["containers"]);
    assert_eq!(same["checks"], after["checks"]);
    // A machine isn't everybody's business.
    assert_eq!(w.api(&w.bob, "GET", "/ci/runners", None).status, 403);
}

#[test]
fn conf_ci_02_two_machines_cannot_share_a_registration_token() {
    let w = World::start();
    let token = registration(&w.s, &w.alice, DEMO);
    let mut answers: Vec<_> = std::thread::scope(|scope| {
        let tries: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| call(&w.s, REGISTER, None, &runner(&token)).status))
            .collect();
        tries.into_iter().map(|t| t.join().unwrap()).collect()
    });
    answers.sort_unstable();
    assert_eq!(answers, [200, 401, 401, 401]);
    assert_eq!(count(&w.s, "runners"), "1");
}

#[test]
fn conf_ci_02_registration_tokens_end() {
    let w = World::start();
    // After an hour.
    let late = registration(&w.s, &w.alice, DEMO);
    w.s.db
        .execute("UPDATE runner_registrations SET expires_at = now() - interval '1 second'");
    assert_eq!(call(&w.s, REGISTER, None, &runner(&late)).status, 401);
    // With the rights of who made it.
    let role = |role: &str| {
        let body = Some(json!({"role": role}));
        let r = w.api(&w.alice, "PUT", "/collaborators/bob", body);
        assert!(r.status < 300, "{}", r.body);
    };
    role("admin");
    let lost = registration(&w.s, &w.bob, DEMO);
    role("write");
    assert_eq!(call(&w.s, REGISTER, None, &runner(&lost)).status, 401);
    // With their account.
    role("admin");
    let gone = registration(&w.s, &w.bob, DEMO);
    w.s.db
        .execute(&format!("UPDATE users SET state = 'suspended' WHERE {BOB}"));
    assert_eq!(call(&w.s, REGISTER, None, &runner(&gone)).status, 401);
    assert_eq!(count(&w.s, "runners"), "0");
    // Making one clears those that have expired.
    registration(&w.s, &w.alice, DEMO);
    assert_eq!(
        count(&w.s, "runner_registrations WHERE expires_at < now()"),
        "0"
    );
}

#[test]
fn conf_sec_02_only_admins_add_runners() {
    let w = World::start();
    w.s.create_user("boss", slath_tests::server::PASSWORD, true);
    let site = token(&w.s, "boss", &["admin", "user:write"]);
    let owner = token(&w.s, "bob", &["user:write"]);
    let body = json!({"name": "acme", "display_name": "Acme"});
    let r =
        w.s.client()
            .api("POST", "/api/v1/orgs", Some(&owner), Some(&body));
    assert_eq!(r.status, 201, "{}", r.body);
    let org = "/api/v1/orgs/acme/ci/runners/registration-token";
    let instance = "/api/v1/admin/ci/runners/registration-token";
    let dave = token(&w.s, "dave", &["repo:write", "user:write"]);
    for (who, path, status) in [
        (&w.bob, DEMO, 403),
        (&w.carol, DEMO, 403),
        (&w.agent, DEMO, 403),
        (&dave, DEMO, 404),
        (&dave, org, 403),
        (&dave, instance, 404),
        // Without the scope for it.
        (&w.alice, instance, 404),
        (&w.bob, org, 403),
    ] {
        let r = w.s.client().api("POST", path, Some(who), None);
        assert_eq!(r.status, status, "{path}: {}", r.body);
    }
    assert_eq!(w.s.client().api("POST", DEMO, None, None).status, 401);
    // Many clients name the type also if they send nothing.
    let json = [("content-type", "application/json")];
    let mut c = w.s.client();
    let r = c.api_with("POST", DEMO, Some(&w.alice), None, &json);
    assert_eq!(r.status, 201, "{}", r.body);
    w.s.db.execute("DELETE FROM runner_registrations");
    assert_eq!(count(&w.s, "runner_registrations"), "0");

    for (who, path, scope) in [(&owner, org, "org"), (&site, instance, "instance")] {
        let token = registration(&w.s, who, path);
        let mut request = runner(&token);
        request["name"] = json!(scope);
        assert_eq!(call(&w.s, REGISTER, None, &request).status, 200, "{path}");
    }
    let scopes = w.s.db.query_one(
        "SELECT string_agg(r.name || ':' || coalesce(o.id::text = r.org_id::text, false), ' '
             ORDER BY r.name)
         FROM runners r LEFT JOIN organizations o ON o.id = r.org_id WHERE r.repo_id IS NULL",
    );
    assert_eq!(scopes, "instance:false org:true");
}

#[test]
fn conf_sec_02_runners_and_accounts_do_not_mix() {
    let w = World::start();
    let token = registration(&w.s, &w.alice, DEMO);
    let r = call(&w.s, REGISTER, None, &runner(&token));
    let credential = r.json()["credential"].as_str().unwrap().to_owned();
    // A runner is nobody to the rest of Slath.
    let unused = registration(&w.s, &w.alice, DEMO);
    for secret in [&credential, &unused] {
        for path in ["/api/v1/user", "/api/v1/repos/alice/demo"] {
            let r = w.s.client().api("GET", path, Some(secret), None);
            assert_eq!(r.status, 401, "{path}: {}", r.body);
        }
        let git = "/alice/demo.git/info/refs?service=git-upload-pack";
        for user in ["alice", "x-access-token"] {
            use base64::Engine as _;
            let basic = format!("{user}:{secret}");
            let basic = base64::engine::general_purpose::STANDARD.encode(basic);
            let basic = format!("Basic {basic}");
            let r = w.s.client().get_with(git, &[("authorization", &basic)]);
            assert_eq!(r.status, 401, "{}", r.body);
        }
    }
    // And other credentials register nothing.
    for secret in [&w.alice, &w.agent, &credential, &"slath_reg_x".to_owned()] {
        let r = call(&w.s, REGISTER, None, &runner(secret));
        assert_eq!(r.status, 401, "{}", r.body);
    }
}

#[test]
fn conf_ci_02_other_versions_of_the_protocol_are_told_what_to_update() {
    let w = World::start();
    let token = registration(&w.s, &w.alice, DEMO);
    for (version, says) in [
        (None, "header is missing"),
        (Some("new"), "header is missing"),
        (Some("0"), "update slath-runner"),
        (Some("2"), "update the Slath server"),
    ] {
        let headers: Vec<_> = version
            .map(|v| ("slath-runner-protocol", v))
            .into_iter()
            .collect();
        // Whatever that version's body looks like.
        for body in [json!({"other": 1}), runner(&token)] {
            let r =
                w.s.client()
                    .api_with("POST", REGISTER, None, Some(&body), &headers);
            assert_eq!(r.status, 400, "{}", r.body);
            assert_eq!(r.json()["code"], "bad_request");
            let detail = r.json()["detail"].as_str().unwrap().to_owned();
            assert!(detail.contains(says), "{detail}");
            assert_eq!(r.header("slath-runner-protocol"), Some("1"));
        }
    }
    assert_eq!(call(&w.s, REGISTER, None, &runner(&token)).status, 200);
}
