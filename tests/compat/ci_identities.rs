// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities of CI jobs, and the keys that sign them.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::{GitClient, TestServer};

use crate::ci_mr_runs::open;
use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n\
    ci_identities_per_job = 3\n";

const DEPLOY: &str = "\
name: Deploy
on: push
jobs:
  ship: {runs-on: linux, permissions: {id-token: write}, steps: [{run: x}]}
";

/// Asks for an identity as tools do.
fn ask(s: &TestServer, identity: &Value, audience: &str) -> Resp {
    let given = &identity["given"];
    let url = given["url"].as_str().unwrap();
    let path = url.strip_prefix(s.base().trim_end_matches('/')).unwrap();
    // Some write the scheme in lower case.
    let token = format!("bearer {}", given["token"].as_str().unwrap());
    let path = format!("{path}{audience}");
    s.client().get_with(&path, &[("Authorization", &token)])
}

/// What an identity says, after its signature was checked against the
/// published keys.
fn read(s: &TestServer, answer: &Resp) -> Value {
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let answer = answer.json();
    let token = answer["value"].as_str().unwrap();
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let (header, claims) = signed.split_once('.').unwrap();
    let bytes = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
    let object = |text: &str| -> Value { serde_json::from_slice(&bytes(text)).unwrap() };
    let header = object(header);
    let keys = published(s);
    let mut keys = keys["keys"].as_array().unwrap().iter();
    let key = keys.find(|key| key["kid"] == header["kid"]).unwrap();
    let part = |name: &str| bytes(key[name].as_str().unwrap());
    let key = RsaPublicKeyComponents {
        n: part("n"),
        e: part("e"),
    };
    let is_valid = key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &bytes(signature),
    );
    assert!(is_valid.is_ok(), "{token}");
    object(claims)
}

fn id(s: &TestServer, of: &str) -> String {
    s.db.query_one(&format!("SELECT id::text FROM {of}"))
}

/// The published keys, as anyone gets them.
fn published(s: &TestServer) -> Value {
    let r = s.client().get("/.well-known/jwks.json");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("public, max-age=3600"));
    r.json()
}

fn names(keys: &Value) -> BTreeSet<String> {
    let keys = keys["keys"].as_array().unwrap().iter();
    keys.map(|key| key["kid"].as_str().unwrap().to_owned())
        .collect()
}

/// Lets all keys be this much older.
fn wait_days(s: &TestServer, days: u32) {
    s.db.execute(&format!(
        "UPDATE ci_identity_keys SET created_at = created_at - interval '{days} days'"
    ));
}

#[test]
fn conf_ci_16_anyone_can_read_who_signs_and_with_which_keys() {
    let w = World::start_with(CONFIG);
    let r = w.s.client().get("/.well-known/openid-configuration");
    assert_eq!(r.status, 200, "{}", r.body);
    let about = r.json();
    let base = w.s.base();
    assert_eq!(about["issuer"], json!(base.trim_end_matches('/')));
    assert_eq!(
        about["jwks_uri"],
        json!(format!(
            "{}/.well-known/jwks.json",
            base.trim_end_matches('/')
        ))
    );
    assert_eq!(
        about["id_token_signing_alg_values_supported"],
        json!(["RS256"])
    );
    // The first one who asks makes the first key, and all others get it.
    let keys = published(&w.s);
    assert_eq!(keys, published(&w.s));
    let key = keys["keys"][0].as_object().unwrap();
    let members: Vec<&String> = key.keys().collect();
    assert_eq!(members, ["alg", "e", "kid", "kty", "n", "use"]);
    assert_eq!(names(&keys).len(), 1);
}

#[test]
fn conf_ci_16_keys_renew_themselves() {
    let w = World::start_with(CONFIG);
    let first = names(&published(&w.s));
    wait_days(&w.s, 89);
    assert_eq!(names(&published(&w.s)), first);
    wait_days(&w.s, 1);
    // The new one is published at once, and the old one stays.
    let both = names(&published(&w.s));
    assert_eq!(both.len(), 2);
    assert!(both.is_superset(&first));
    wait_days(&w.s, 1);
    assert_eq!(names(&published(&w.s)), both, "the new one signs now");
    wait_days(&w.s, 1);
    let left = names(&published(&w.s));
    assert_eq!(left.len(), 1);
    assert!(left.is_disjoint(&first));
}

#[test]
fn conf_ci_16_keys_can_be_replaced_at_once() {
    let w = World::start_with(CONFIG);
    published(&w.s);
    wait_days(&w.s, 90);
    let both = names(&published(&w.s));
    assert_eq!(both.len(), 2);
    let replace = ["admin", "replace-identity-keys", "--output", "json"];
    let (is_ok, out, err) = w.s.slath(&replace, None);
    assert!(is_ok, "{err}");
    let said: Value = serde_json::from_str(&out).unwrap();
    let left = names(&published(&w.s));
    assert_eq!(json!(left), json!([said["key"]]));
    assert!(left.is_disjoint(&both));
}

#[test]
fn conf_ci_16_an_instance_without_ci_publishes_no_keys() {
    let w = World::start_with("[ci]\nenabled = false\n");
    for path in ["openid-configuration", "jwks.json"] {
        let r = w.s.client().get(&format!("/.well-known/{path}"));
        assert_eq!(r.status, 404, "{path}");
    }
}

#[test]
fn conf_ci_16_an_identity_says_what_the_job_is() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), DEPLOY);
    let task = next(&w.s, &runner);
    let identity = &task["identity"];
    let base = w.s.base();
    let base = base.trim_end_matches('/');
    let claims = read(&w.s, &ask(&w.s, identity, "&audience=sigstore"));
    let repo = id(&w.s, "repositories WHERE name = 'demo'");
    let alice = id(
        &w.s,
        "users WHERE namespace_id = (SELECT id FROM namespaces WHERE name = 'alice')",
    );
    let sha = &task["contexts"]["github"]["sha"];
    let file = "alice/demo/.slath/workflows/ci.yml@refs/heads/main";
    let expected = json!({
        "iss": base, "aud": "sigstore",
        "sub": format!("repo:alice@{alice}/demo@{repo}:ref:refs/heads/main"),
        "iat": claims["iat"], "nbf": claims["iat"], "exp": claims["iat"].as_i64().unwrap() + 300,
        "jti": id(&w.s, "ci_identities"),
        "repository": "alice/demo", "repository_id": repo,
        "repository_owner": "alice", "repository_owner_id": alice,
        "repository_visibility": "private",
        "ref": "refs/heads/main", "ref_type": "branch", "sha": sha,
        "head_ref": "", "base_ref": "", "event_name": "push",
        "workflow": "Deploy", "workflow_ref": file, "workflow_sha": sha,
        "job_workflow_ref": file, "job_workflow_sha": sha,
        "run_id": id(&w.s, "workflow_runs"), "run_number": "1", "run_attempt": "1",
        "run_url": format!("{base}/alice/demo/runs/1"),
        "job": "ship", "job_id": id(&w.s, "ci_jobs"),
        "actor": "alice", "actor_id": alice,
        "trust": "trusted", "runner_environment": "self-hosted",
    });
    assert_eq!(claims, expected);
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    assert!((now - claims["iat"].as_i64().unwrap()).abs() < 60);
    // Whoever sets up a service can look up which claims there are.
    let about = w.s.client().get("/.well-known/openid-configuration").json();
    let known = about["claims_supported"].as_array().unwrap().iter();
    let known: BTreeSet<&str> = known.map(|name| name.as_str().unwrap()).collect();
    let said = claims.as_object().unwrap().keys();
    assert_eq!(known, said.map(String::as_str).collect());

    // Without an audience it's for whoever knows the owner.
    let claims = read(&w.s, &ask(&w.s, identity, ""));
    assert_eq!(claims["aud"], json!(format!("{base}/alice")));
    // What was given is written down, and nothing of it is in the log.
    let kept = "SELECT string_agg(audience, ' ' ORDER BY created_at, id) FROM ci_identities";
    assert_eq!(w.s.db.query_one(kept), format!("sigstore {base}/alice"));
    let log = w.s.log();
    assert!(!log.contains("eyJ") && !log.contains("slath_idt_"), "{log}");
}

#[test]
fn conf_ci_16_an_identity_is_given_only_to_a_running_job_and_not_too_often() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), DEPLOY);
    let task = next(&w.s, &runner);
    let identity = &task["identity"];
    // Neither token can do what the other one is for.
    let other = |token: &Value| json!({"given": {"url": identity["given"]["url"], "token": token}});
    for token in [&task["token"], &json!(runner), &json!(w.alice), &json!("x")] {
        assert_eq!(ask(&w.s, &other(token), "").status, 401, "{token}");
    }
    let token = identity["given"]["token"].as_str().unwrap();
    assert_eq!(w.api(token, "GET", "/commits", None).status, 401);
    let long = format!("&audience={}", "a".repeat(256));
    for audience in ["&audience=", "&audience=a%20b", "&audience=%C3%A4", &long] {
        let r = ask(&w.s, identity, audience);
        assert_eq!(r.status, 422, "{audience}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], "audience");
    }
    for _ in 0..3 {
        read(&w.s, &ask(&w.s, identity, "&audience=a"));
    }
    let r = ask(&w.s, identity, "&audience=a");
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("has got 3 identities"), "{}", r.body);

    w.s.db.execute("DELETE FROM ci_identities");
    read(&w.s, &ask(&w.s, identity, "&audience=a"));
    report(&w.s, &runner, &task, &end("success"));
    assert_eq!(ask(&w.s, identity, "&audience=a").status, 401, "it's over");
}

#[test]
fn conf_ci_16_only_code_of_people_with_write_access_gets_an_identity() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let runner = register(&w, &json!({}));
    let workflow = "on: {push: {branches: ['agent*']}, pull_request: {}}\n\
        permissions: {id-token: write}\njobs:\n  a: {runs-on: linux, steps: [{run: x}]}\n  \
        b: {runs-on: linux, permissions: write-all, steps: [{run: x}]}\n";
    commit(&git, &dir, &[(".slath/workflows/ci.yml", workflow)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    // Another permission doesn't include it, whatever its name says.
    let both = || {
        let tasks = [next(&w.s, &runner), next(&w.s, &runner)];
        tasks.map(|task| (task["job"]["id"].clone(), task["identity"].clone()))
    };

    // Alice opens a merge request.
    commit(&git, &dir, &[("a.txt", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    open(
        &w,
        &w.alice,
        json!({"source_branch": "topic", "title": "Topic"}),
    );
    settled(&w.s);
    let [(_, identity), (_, none)] = both();
    assert_eq!(none, Value::Null);
    let claims = read(&w.s, &ask(&w.s, &identity, ""));
    let subject = claims["sub"].as_str().unwrap();
    assert!(subject.ends_with(":pull_request"), "{subject}");
    let said = [&claims["head_ref"], &claims["base_ref"], &claims["ref"]];
    assert_eq!(said, ["topic", "main", "refs/merge-requests/2/head"]);

    // The bot's code is trusted with secrets, but not with this.
    w.s.db
        .execute("UPDATE repositories SET trust_bot_runs = 'always'");
    commit(&git, &dir, &[("a.txt", "b")]);
    let agent = http_url(&w.s, &w.agent, "alice/demo");
    git.ok(&dir, &["push", "-q", &agent, "HEAD:agent"]);
    settled(&w.s);
    let [(job, refused), (_, none)] = both();
    assert_eq!((job, none), (json!("a"), Value::Null));
    let why = refused["refused"]["why"].as_str().unwrap();
    assert!(why.contains("Only code that people"), "{why}");
}
