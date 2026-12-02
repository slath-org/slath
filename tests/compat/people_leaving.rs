// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! People leaving (AUTH-09): losing write access, however it goes, stops
//! the work orders that depend on the person and leaves the merge requests
//! they answered for without anyone accountable, until a writer takes
//! over. Organization bots keep working.

use serde_json::{Value, json};
use slath_tests::server::{PASSWORD, TestServer};

use crate::work_orders::{World, bot, claimed_with, token, url_with, wait_revisions};

fn api(
    s: &TestServer,
    tok: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> slath_tests::http::Resp {
    s.client()
        .api(method, &format!("/api/v1{path}"), Some(tok), body.as_ref())
}

/// The accountable person of `repo`'s merge request `n`, as `tok` reads it.
fn accountable(s: &TestServer, tok: &str, repo: &str, n: i64) -> Value {
    let r = api(
        s,
        tok,
        "GET",
        &format!("/repos/{repo}/merge-requests/{n}"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["accountable"].clone()
}

/// The `accountable` requirement's state of `repo`'s merge request `n`.
fn requirement(s: &TestServer, tok: &str, repo: &str, n: i64) -> Value {
    let r = api(
        s,
        tok,
        "GET",
        &format!("/repos/{repo}/merge-requests/{n}/mergeability"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == "accountable")
        .map_or(Value::Null, |x| x["state"].clone())
}

/// Order `n` of `repo`: `(state, end_reason, end_cause)`.
fn order(s: &TestServer, tok: &str, repo: &str, n: i64) -> (Value, Value, Value) {
    let r = api(
        s,
        tok,
        "GET",
        &format!("/repos/{repo}/work-orders/{n}"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let o = r.json();
    (
        o["state"].clone(),
        o["end_reason"].clone(),
        o["end_cause"].clone(),
    )
}

fn open_mr(s: &TestServer, tok: &str, repo: &str, branch: &str) -> i64 {
    let r = api(
        s,
        tok,
        "POST",
        &format!("/repos/{repo}/merge-requests"),
        Some(json!({"source_branch": branch, "title": format!("From {branch}")})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    r.json()["number"].as_i64().unwrap()
}

/// Pushes the bookmark `name` with jj to alice/demo as `tok`.
fn jj_push(w: &World, tok: &str, name: &str) {
    let url = url_with(w, tok);
    let (version, bin) = crate::jj::jj_binaries().into_iter().next().unwrap();
    let jj = crate::jj::Jj::new(&version, &bin);
    let d = tempfile::tempdir().unwrap();
    let j = d.path().join("j");
    jj.ok(d.path(), &["git", "clone", &url, j.to_str().unwrap()]);
    jj.ok(&j, &["new", "main", "-m", name]);
    std::fs::write(j.join(name), "jj\n").unwrap();
    jj.ok(&j, &["bookmark", "create", name, "-r", "@"]);
    let out = jj.run(&j, &["git", "push", "--allow-new", "--bookmark", name]);
    if !out.status.success() {
        jj.ok(&j, &["git", "push", "--bookmark", name]);
    }
}

#[test]
fn conf_auth_09_losing_a_direct_role_stops_orders_and_accountability() {
    let w = World::start();
    let repo = "alice/demo";
    // Order 1: bob delegated it to alice's bot, which pushed wo/1/fix.
    let (_, task, _git, _dir) = claimed_with(&w, json!({}));
    let by_order = open_mr(&w.s, &task, repo, "wo/1/fix");
    // bob's own merge requests, one Git-made and one jj-made.
    let by_git = open_mr(&w.s, &w.bob, repo, "topic");
    jj_push(&w, &w.bob, "bob-jj");
    let by_jj = open_mr(&w.s, &w.bob, repo, "bob-jj");
    for n in [by_order, by_git, by_jj] {
        wait_revisions(&w, n, 1);
        assert_eq!(accountable(&w.s, &w.alice, repo, n)["name"], "bob");
    }
    // Order 2: alice delegated another issue to bob's bot.
    let r = w.api(&w.alice, "POST", "/issues", Some(json!({"title": "Two"})));
    assert_eq!(r.status, 201, "{}", r.body);
    let issue = r.json()["number"].clone();
    let bobbot = bot(&w.s, "bob", "bobbot", "work_orders:claim");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/bobbot",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = w.api(
        &w.alice,
        "POST",
        "/work-orders",
        Some(json!({"target": {"issue": issue}, "bot": "bobbot", "goal": "Two"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.api(&bobbot, "POST", "/work-orders/2/claim", None);
    assert_eq!(r.status, 201, "{}", r.body);
    let bob_task = r.json()["token"].as_str().unwrap().to_owned();

    // bob keeps read access but loses write.
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/bob",
        Some(json!({"role": "read"})),
    );
    assert!(r.status < 300, "{}", r.body);
    // The task tokens fail at once, and their orders say why.
    for (t, n, cause) in [(&task, 1, "creator"), (&bob_task, 2, "bot")] {
        assert_eq!(w.api(t, "GET", "/issues/1", None).status, 401);
        assert_eq!(
            order(&w.s, &w.alice, repo, n),
            (json!("ended"), json!("stopped"), json!(cause))
        );
    }
    let page =
        w.s.login("alice", PASSWORD)
            .get("/alice/demo/work-orders/1");
    assert!(
        page.body
            .contains("The person who delegated it no longer has write access."),
        "{}",
        page.body
    );
    // Nobody answers for bob's merge requests, so none can land.
    for n in [by_order, by_git, by_jj] {
        assert_eq!(accountable(&w.s, &w.alice, repo, n), Value::Null, "!{n}");
        assert_eq!(requirement(&w.s, &w.alice, repo, n), "unmet", "!{n}");
    }
    // A writer takes over one; restoring bob's role gives him the rest back.
    let r = w.api(
        &w.alice,
        "POST",
        &format!("/merge-requests/{by_git}/accountable/take"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(requirement(&w.s, &w.alice, repo, by_git), "met");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/bob",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(accountable(&w.s, &w.alice, repo, by_jj)["name"], "bob");
    assert_eq!(accountable(&w.s, &w.alice, repo, by_git)["name"], "alice");
    // Ended orders stay ended.
    assert_eq!(order(&w.s, &w.alice, repo, 1).0, "ended");
}

/// The organization `acme` owned by alice, its private repository
/// acme/app with a `main` and a branch `topic`, the issue #1, and its bot
/// `acme-ci` with write access: the server, alice's and bob's tokens, and
/// the bot's token.
fn org_world() -> (TestServer, String, String, String) {
    let s = TestServer::start_with(&[]);
    s.create_user("alice", PASSWORD, false);
    s.create_user("bob", PASSWORD, false);
    let all = ["repo:write", "issues:write", "mrs:write", "user:write"];
    let alice = token(&s, "alice", &all);
    let bob = token(&s, "bob", &all);
    let mut a = s.login("alice", PASSWORD);
    let r = slath_tests::http::submit(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    slath_tests::http::create_repo(&mut a, "acme", "app", "private");
    let r = api(
        &s,
        &alice,
        "PUT",
        "/orgs/acme/members/bob",
        Some(json!({"role": "member"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let demo = s.url(&slath_tests::server::DEMO);
    let (_, rest) = demo.split_once('@').unwrap();
    let (host, _) = rest.split_once('/').unwrap();
    let url = format!("http://git:{alice}@{host}/acme/app.git");
    git.ok(p, &["init", "-q", "-b", "main"]);
    std::fs::write(p.join("README"), "app\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "init"]);
    for b in ["team", "owner"] {
        git.ok(p, &["switch", "-q", "-C", b, "main"]);
        std::fs::write(p.join(b), "x\n").unwrap();
        git.ok(p, &["add", "-A"]);
        git.ok(p, &["commit", "-q", "-m", b]);
    }
    git.ok(p, &["push", "-q", &url, "main", "team", "owner"]);
    let (ok, out, err) = s.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "acme",
            "--name",
            "acme-ci",
            "--token-scopes",
            "repo:read,work_orders:claim",
            "--repo",
            "acme/app",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    let ci: Value = serde_json::from_str(&out).unwrap();
    let r = api(
        &s,
        &alice,
        "PUT",
        "/repos/acme/app/collaborators/acme-ci",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    (s, alice, bob, ci["token"].as_str().unwrap().to_owned())
}

#[test]
fn conf_auth_09_losing_a_team_or_organization_role_does_the_same() {
    let (s, alice, bob, ci) = org_world();
    let repo = "acme/app";
    let mut a = s.login("alice", PASSWORD);
    let form = |a: &mut slath_tests::http::Client, page: &str, action: &str, f: &[(&str, &str)]| {
        let r = slath_tests::http::submit(a, page, action, f);
        assert_eq!(r.status, 303, "{action}: {}", r.body);
    };
    form(
        &mut a,
        "/acme/-/teams",
        "/acme/-/teams",
        &[("name", "devs"), ("description", "")],
    );
    form(
        &mut a,
        "/acme/-/teams/devs",
        "/acme/-/teams/devs/members",
        &[("username", "bob")],
    );
    let role = |r: &str| json!({"role": r});
    for (n, how) in [(1_i64, "team"), (2, "owner")] {
        // bob gets write access one way …
        if how == "team" {
            form(
                &mut a,
                "/acme/app/settings/access",
                "/acme/app/settings/access/teams",
                &[("team", "devs"), ("role", "write")],
            );
        } else {
            let r = api(
                &s,
                &alice,
                "PUT",
                "/orgs/acme/members/bob",
                Some(role("owner")),
            );
            assert!(r.status < 300, "{}", r.body);
        }
        // … opens a merge request and delegates an issue to the org's bot.
        let mr = open_mr(&s, &bob, repo, how);
        let r = api(
            &s,
            &bob,
            "POST",
            &format!("/repos/{repo}/issues"),
            Some(json!({"title": how})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        let issue = r.json()["number"].as_i64().unwrap();
        let r = api(
            &s,
            &bob,
            "POST",
            &format!("/repos/{repo}/work-orders"),
            Some(json!({"target": {"issue": issue}, "bot": "acme-ci", "goal": how})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        let r = api(
            &s,
            &ci,
            "POST",
            &format!("/repos/{repo}/work-orders/{n}/claim"),
            None,
        );
        assert_eq!(r.status, 201, "{}", r.body);
        let task = r.json()["token"].as_str().unwrap().to_owned();
        assert_eq!(accountable(&s, &alice, repo, mr)["name"], "bob");
        // … and loses it the same way.
        if how == "team" {
            form(
                &mut a,
                "/acme/app/settings/access",
                "/acme/app/settings/access/teams/devs/remove",
                &[],
            );
        } else {
            let r = api(
                &s,
                &alice,
                "PUT",
                "/orgs/acme/members/bob",
                Some(role("member")),
            );
            assert!(r.status < 300, "{}", r.body);
        }
        assert_eq!(
            api(
                &s,
                &task,
                "GET",
                &format!("/repos/{repo}/issues/{issue}"),
                None
            )
            .status,
            401,
            "{how}"
        );
        assert_eq!(
            order(&s, &alice, repo, n),
            (json!("ended"), json!("stopped"), json!("creator")),
            "{how}"
        );
        assert_eq!(accountable(&s, &alice, repo, mr), Value::Null, "{how}");
        assert_eq!(requirement(&s, &alice, repo, mr), "unmet", "{how}");
        // The organization's bot is unaffected: it still reads and claims.
        assert_eq!(
            api(&s, &ci, "GET", &format!("/repos/{repo}"), None).status,
            200
        );
        let r = api(&s, &ci, "GET", "/user/work-orders", None);
        assert_eq!(r.status, 200, "{}", r.body);
    }
}
