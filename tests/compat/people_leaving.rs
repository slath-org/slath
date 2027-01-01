// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! People leaving: losing write access, however it goes, stops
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
    let (claimer, task, _git, _dir) = claimed_with(&w, json!({}));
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
    // Claiming an order cut off from its delegator ends it, and makes no
    // token that would fail on its first use.
    let r = w.api(&claimer, "POST", "/work-orders/1/claim", None);
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["code"], "ended");
    assert!(!r.body.contains("slath_tsk_"));
    assert_eq!(
        order(&w.s, &w.alice, repo, 1),
        (json!("ended"), json!("stopped"), json!("creator"))
    );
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

#[test]
fn conf_auth_09_deleting_an_account_lists_and_does_what_depends_on_the_person() {
    let w = World::start();
    let repo = "alice/demo";
    // bob delegated order 1, opened a merge request, owns a bot with write
    // access, and asked for a context record.
    let (_, task, _git, _dir) = claimed_with(&w, json!({}));
    let by_bob = open_mr(&w.s, &w.bob, repo, "topic");
    wait_revisions(&w, by_bob, 1);
    bot(&w.s, "bob", "bobbot", "repo:read");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/bobbot",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = w.api(
        &w.agent,
        "POST",
        "/context-records",
        Some(json!({
            "schema": "slath-context/1",
            "agent": {"name": "coder", "model": "some-model", "tool": "cli"},
            "initiated_by": "bob",
            "summary": {"intent": "Parse", "outcome": "Done", "open_items": []},
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let record = r.json()["id"].as_str().unwrap().to_owned();
    let r = w.api(
        &w.alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "main", "required_approvals": 1, "single_maintainer": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let policy = |want: Value| {
        let r = w.api(
            &w.alice,
            "GET",
            &format!("/merge-requests/{by_bob}/mergeability"),
            None,
        );
        assert_eq!(r.json()["one_maintainer"], want, "{}", r.body);
    };
    policy(json!({"maintainer": null, "applies": false}));

    // A repository of bob's blocks it.
    let mut b = w.s.login("bob", PASSWORD);
    slath_tests::http::create_repo(&mut b, "bob", "mine", "private");
    let page = b.get("/-/settings/delete");
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("can’t be deleted yet"), "{}", page.body);
    assert!(page.body.contains("bob/mine"), "{}", page.body);
    assert!(!page.body.contains("Delete account bob"), "{}", page.body);
    // Repositories can't be handed over, so nothing suggests it.
    assert!(page.body.contains("Delete your repositories"));
    let token = slath_tests::http::csrf_token(&page.body).unwrap();
    let r = b.post_form(
        "/-/settings/delete",
        &[("_csrf", &token), ("confirm", "bob")],
    );
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("delete bob/mine first"), "{}", r.body);
    assert!(!r.body.contains("ransfer"), "{}", r.body);
    let r = slath_tests::http::submit(
        &mut b,
        "/bob/mine/settings/danger",
        "/bob/mine/settings/danger",
        &[("confirm", "bob/mine")],
    );
    assert_eq!(r.status, 303, "{}", r.body);

    // The page lists what it will do, and wants the username.
    let page = b.get("/-/settings/delete");
    for text in [
        "bobbot",
        "alice/demo work order 1",
        &format!("alice/demo!{by_bob}"),
        "Delete account bob",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let r = slath_tests::http::submit(
        &mut b,
        "/-/settings/delete",
        "/-/settings/delete",
        &[("confirm", "alice")],
    );
    assert_eq!(r.status, 422, "{}", r.body);
    let r = slath_tests::http::submit(
        &mut b,
        "/-/settings/delete",
        "/-/settings/delete",
        &[("confirm", "bob")],
    );
    assert_eq!(r.status, 303, "{}", r.body);

    // Signed out everywhere, and the name stays taken.
    assert_eq!(b.get("/-/settings/profile").status, 401);
    assert_eq!(w.api(&w.bob, "GET", "/issues/1", None).status, 401);
    let (ok, _, _) = w.s.slath(
        &[
            "admin",
            "create-user",
            "--username",
            "bob",
            "--email",
            "b@example.org",
        ],
        Some("password-for-bob\n"),
    );
    assert!(!ok, "bob was taken over");
    // The bot stopped, with the reason; the order ended.
    assert_eq!(
        w.s.db
            .query_one("SELECT data->>'reason' FROM audit_events WHERE action = 'bot.stop'"),
        "owner_deleted"
    );
    assert_eq!(w.api(&task, "GET", "/issues/1", None).status, 401);
    assert_eq!(
        order(&w.s, &w.alice, repo, 1),
        (json!("ended"), json!("stopped"), json!("creator"))
    );
    // Nobody answers for bob's merge request until alice takes it.
    assert_eq!(accountable(&w.s, &w.alice, repo, by_bob), Value::Null);
    assert_eq!(requirement(&w.s, &w.alice, repo, by_bob), "unmet");
    let r = w.api(
        &w.alice,
        "POST",
        &format!("/merge-requests/{by_bob}/accountable/take"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(requirement(&w.s, &w.alice, repo, by_bob), "met");
    // The record stays, for a deleted user; alice is the one maintainer.
    let r = w.api(&w.alice, "GET", &format!("/context-records/{record}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["initiated_by"], Value::Null);
    let page =
        w.s.login("alice", PASSWORD)
            .get(&format!("/alice/demo/-/context/{record}"));
    assert!(page.body.contains("deleted user"), "{}", page.body);
    policy(json!({"maintainer": "alice", "applies": true}));
    assert_eq!(
        w.s.db
            .query_one("SELECT count(*)::text FROM audit_events WHERE action = 'user.delete'"),
        "1"
    );
}

#[test]
fn conf_auth_09_administrators_delete_accounts_from_the_command_line() {
    let (s, alice, _bob, ci) = org_world();
    // alice is acme's only owner and owns no repository of her own.
    let (ok, out, err) = s.slath(
        &[
            "admin",
            "delete-user",
            "--username",
            "alice",
            "--output",
            "json",
        ],
        None,
    );
    assert!(!ok, "{out}");
    assert!(
        err.contains("another owner") || out.contains("another owner"),
        "{out}{err}"
    );
    let r = api(
        &s,
        &alice,
        "PUT",
        "/orgs/acme/members/bob",
        Some(json!({"role": "owner"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let (ok, out, err) = s.slath(
        &[
            "admin",
            "delete-user",
            "--username",
            "alice",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    assert_eq!(api(&s, &alice, "GET", "/repos/acme/app", None).status, 401);
    // The organization's bot keeps working.
    assert_eq!(api(&s, &ci, "GET", "/repos/acme/app", None).status, 200);
    let (ok, _, _) = s.slath(&["admin", "delete-user", "--username", "alice"], None);
    assert!(!ok, "a deleted account was deleted again");
}

/// The only active administrator can't delete their own account, since
/// nobody could make another one in the browser; the command line can.
#[test]
fn conf_auth_09_last_admin_stays() {
    const PAGE: &str = "/-/settings/delete";
    let s = TestServer::start_with(&[]);
    for name in ["first", "deputy", "third"] {
        s.create_user(name, PASSWORD, true);
    }
    let set = |name: &str, what: &str| {
        s.db.execute(&format!(
            "UPDATE users SET {what} WHERE namespace_id = (SELECT id FROM namespaces WHERE name = '{name}')"
        ));
    };
    // Suspended and demoted people don't count.
    set("deputy", "state = 'suspended'");
    set("third", "is_admin = false");
    let mut first = s.login("first", PASSWORD);
    let page = first.get(PAGE).body;
    assert!(
        page.contains("Make someone else an administrator"),
        "{page}"
    );
    assert!(!page.contains("Delete account first"), "{page}");
    // Someone who isn't one is asked nothing about it.
    let mut third = s.login("third", PASSWORD);
    let page = third.get(PAGE);
    assert!(page.body.contains("Delete account third"), "{}", page.body);
    // The form of a page opened before is refused, too.
    let token = slath_tests::http::csrf_token(&first.get("/-/settings/security").body).unwrap();
    let r = first.post_form(PAGE, &[("_csrf", &token), ("confirm", "first")]);
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(
        r.body.contains("make someone else an administrator first"),
        "{}",
        r.body
    );

    // Two who leave at the same moment: one stays, whoever it is.
    set("deputy", "state = 'active'");
    let names = ["first", "deputy"];
    let clients = names.map(|n| s.login(n, PASSWORD)).into();
    let statuses = slath_tests::http::submit_at_once(clients, |i| {
        (PAGE, PAGE, vec![("confirm", names[i].to_owned())])
    });
    assert_eq!(statuses, [303, 409]);
    let left = s.db.query_one(
        "SELECT n.name::text FROM users u JOIN namespaces n ON n.id = u.namespace_id \
          WHERE u.is_admin AND u.state = 'active'",
    );

    // The command line deletes them and says what's missing now.
    let args = ["admin", "delete-user", "--username", &left];
    let (ok, out, err) = s.slath(&args, None);
    assert!(ok, "{out}{err}");
    assert!(out.contains("no active administrator is left"), "{out}");
}
