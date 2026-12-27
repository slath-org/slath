// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages on which admins set up CI: runners, what runs by itself,
//! secrets, and variables.

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, submit};
use slath_tests::server::PASSWORD;

use crate::ci_runners::{call, runner};
use crate::ci_tasks::next;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const PAGE: &str = "/alice/demo/settings/ci";
const SECRET: &str = "hunter2 & <co>";

fn get(c: &mut Client, path: &str) -> String {
    let r = c.get(path);
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    r.body
}

/// Sends a form of the page `page` and expects to be sent back there.
fn send(c: &mut Client, page: &str, rest: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, &format!("{page}{rest}"), fields);
    assert_eq!(r.status, 303, "{rest}: {}", r.body);
    assert!(r.header("location").unwrap().starts_with(page));
}

/// The token in the command that a page shows.
fn token(r: &Resp) -> String {
    assert_eq!(
        (r.status, r.header("cache-control")),
        (200, Some("no-store"))
    );
    let at = r.body.find("slath_reg_").expect("a token");
    let token = r.body[at..].chars();
    token
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

#[test]
fn conf_ci_03_admins_add_and_change_runners_on_a_page() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    assert!(get(&mut alice, PAGE).contains("No runners of its own."));
    let add = |alice: &mut Client, mode: &str| -> String {
        let r = submit(alice, PAGE, &format!("{PAGE}/runners"), &[("mode", mode)]);
        assert!(r.body.contains("slath-runner"), "{}", r.body);
        assert_eq!(r.body.contains(" --host"), mode == "host", "{}", r.body);
        let mut request = runner(&token(&r));
        (request["name"], request["mode"]) = (json!(format!("<{mode}>")), json!(mode));
        let r = call(&w.s, "/api/runner/v1/register", None, &request);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["credential"].as_str().unwrap().to_owned()
    };
    let credential = add(&mut alice, "container");
    add(&mut alice, "host");
    // A machine for one job can't wait for somebody to allow it.
    let r = submit(
        &mut alice,
        PAGE,
        &format!("{PAGE}/runners"),
        &[("mode", "container"), ("external", "on")],
    );
    let mut request = runner(&token(&r));
    request["name"] = json!("outside");
    let r = call(&w.s, "/api/runner/v1/register", None, &request);
    assert_eq!(r.status, 200, "{}", r.body);
    let accepting = "SELECT string_agg(name, ' ') FROM runners WHERE accepts_external";
    assert_eq!(w.s.db.query_one(accepting), "outside");
    let page = get(&mut alice, PAGE);
    for part in [
        "&#60;container&#62;",
        "Ready",
        "Jobs run directly on the machine",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("slath_reg_"));

    let id = |name: &str| {
        let query = format!("SELECT id::text FROM runners WHERE name = '{name}'");
        w.s.db.query_one(&query)
    };
    let (apart, host) = (id("<container>"), id("<host>"));
    let press = |alice: &mut Client, id: &str, what: &str| {
        let path = format!("{PAGE}/runners/{id}");
        submit(alice, PAGE, &path, &[("do", what)])
    };
    let state = || {
        let query = "SELECT concat_ws(' ', is_disabled, accepts_external) FROM runners
            WHERE name = '<container>'";
        w.s.db.query_one(query)
    };
    for (what, expected) in [
        ("accept", "f t"),
        ("disable", "t t"),
        ("refuse", "t f"),
        ("enable", "f f"),
    ] {
        assert_eq!(press(&mut alice, &apart, what).status, 303);
        assert_eq!(state(), expected);
    }
    let page = get(&mut alice, &format!("{PAGE}/runners/{host}"));
    assert!(page.contains("It never gets code from people without write access"));
    assert!(!page.contains("value=\"accept\""));
    let r = press(&mut alice, &host, "accept");
    assert_eq!(r.status, 422);
    assert!(
        r.body.contains("works directly on its machine"),
        "{}",
        r.body
    );
    assert_eq!(press(&mut alice, &host, "dance").status, 400);

    // Nobody else has the page, and it only changes its own runners.
    for name in ["bob", "carol", "dave"] {
        let mut other = w.s.login(name, PASSWORD);
        assert_eq!(other.get(PAGE).status, 404);
        let page = other.get("/-/settings/profile").body;
        let csrf = slath_tests::http::csrf_token(&page).unwrap();
        let path = format!("{PAGE}/runners/{apart}");
        let r = other.post_form(&path, &[("_csrf", &csrf), ("do", "delete")]);
        assert_eq!(r.status, 404);
    }
    let made = slath_tests::http::create_repo(&mut alice, "alice", "other", "private");
    assert_eq!(made.status, 303);
    let other = "/alice/other/settings/ci";
    let path = format!("{other}/runners/{apart}");
    assert_eq!(
        submit(&mut alice, other, &path, &[("do", "delete")]).status,
        404
    );

    assert_eq!(press(&mut alice, &apart, "delete").status, 303);
    assert!(!get(&mut alice, PAGE).contains("&#60;container&#62;"));
    let body = json!({"version": "0.5.0", "free": 1});
    let r = call(&w.s, "/api/runner/v1/tasks/next", Some(&credential), &body);
    assert_eq!(r.status, 401);
}

#[test]
fn conf_ci_03_admins_set_secrets_and_variables_on_a_page() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    let (secrets, variables) = ("/values/secrets", "/values/variables");
    send(
        &mut alice,
        PAGE,
        secrets,
        &[("name", " KEY "), ("value", SECRET)],
    );
    let page = get(&mut alice, PAGE);
    assert!(page.contains("<code>KEY</code>"), "{page}");
    assert!(!page.contains("hunter2"));
    // A mistake keeps the name, and forgets the value.
    let wrong = [("name", "lower"), ("value", SECRET)];
    let r = submit(&mut alice, PAGE, &format!("{PAGE}{secrets}"), &wrong);
    assert_eq!(r.status, 422);
    assert!(r.body.contains("id=\"secret-name-error\""), "{}", r.body);
    assert!(r.body.contains("value=\"lower\""));
    assert!(!r.body.contains("hunter2"));

    let fields = [("name", "PLACE"), ("value", "<here>"), ("external", "on")];
    send(&mut alice, PAGE, variables, &fields);
    let page = get(&mut alice, PAGE);
    assert!(page.contains("&#60;here&#62;"), "{page}");
    assert!(page.contains("also for runs from outside"));
    let wrong = [("name", "SLATH_X"), ("value", "keep me")];
    let r = submit(&mut alice, PAGE, &format!("{PAGE}{variables}"), &wrong);
    assert_eq!(r.status, 422);
    assert!(r.body.contains("id=\"variable-name-error\"") && r.body.contains("keep me"));

    send(&mut alice, PAGE, "/values/secrets/KEY/delete", &[]);
    send(&mut alice, PAGE, "/values/variables/PLACE/delete", &[]);
    let count =
        "SELECT ((SELECT count(*) FROM ci_secrets) + (SELECT count(*) FROM ci_variables))::text";
    assert_eq!(w.s.db.query_one(count), "0");
    let r = submit(&mut alice, PAGE, &format!("{PAGE}/values/others"), &fields);
    assert_eq!(r.status, 404);
}

#[test]
fn conf_ci_03_admins_say_what_runs_by_itself_on_a_page() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    let rules = "SELECT concat_ws(' ', read_github_workflows, trust_bot_runs,
        auto_approve_external_for) FROM repositories WHERE name = 'demo'";
    let fields = [
        ("auto_approve", "previous_contributors"),
        ("github", "on"),
        ("bots", "isolated"),
    ];
    send(&mut alice, PAGE, "", &fields);
    assert_eq!(w.s.db.query_one(rules), "t isolated previous_contributors");
    send(
        &mut alice,
        PAGE,
        "",
        &[("auto_approve", "none"), ("bots", "always")],
    );
    assert_eq!(w.s.db.query_one(rules), "f always none");
    let wrong = [("auto_approve", "everybody")];
    let r = submit(&mut alice, PAGE, PAGE, &wrong);
    assert_eq!(r.status, 422, "{}", r.body);
}

#[test]
fn conf_ci_03_owners_and_administrators_have_a_page_of_their_own() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    let fields = [("name", "acme"), ("display_name", "")];
    let r = submit(&mut alice, "/-/orgs/new", "/-/orgs", &fields);
    assert_eq!(r.status, 303);
    let page = "/acme/-/ci";
    let fields = [("name", "KEY"), ("value", SECRET), ("to", "all")];
    send(&mut alice, page, "/values/secrets", &fields);
    let of = "SELECT count(*)::text FROM ci_secrets WHERE org_id IS NOT NULL";
    assert_eq!(w.s.db.query_one(of), "1");
    let join = |c: &mut Client, page: &str| {
        let r = submit(c, page, &format!("{page}/runners"), &[]);
        let r = call(&w.s, "/api/runner/v1/register", None, &runner(&token(&r)));
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["credential"].as_str().unwrap().to_owned()
    };
    join(&mut alice, page);
    let mut bob = w.s.login("bob", PASSWORD);
    assert_eq!(bob.get(page).status, 404);
    // Organizations are public, so their pages ask to sign in.
    assert_eq!(w.s.client().get(page).status, 401);

    w.s.create_user("olga", PASSWORD, true);
    let mut root = w.s.login("olga", PASSWORD);
    let page = "/-/admin/ci";
    let credential = join(&mut root, page);
    assert_eq!(next(&w.s, &credential), Value::Null);
    let shown = get(&mut root, page);
    assert!(shown.contains("build-1"), "{shown}");
    assert!(!shown.contains("Secrets"));
    assert_eq!(bob.get(page).status, 404);
    let scopes = "SELECT string_agg(coalesce(org_id::text, 'all'), ' ') FROM runners
        WHERE org_id IS NULL";
    assert_eq!(w.s.db.query_one(scopes), "all");
}

#[test]
fn conf_ci_26_owners_choose_who_gets_a_secret_on_a_page() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    let fields = [("name", "acme"), ("display_name", "")];
    let r = submit(&mut alice, "/-/orgs/new", "/-/orgs", &fields);
    assert_eq!(r.status, 303);
    for name in ["one", "two"] {
        let body = json!({"namespace": "acme", "name": name, "visibility": "private"});
        let r =
            w.s.client()
                .api("POST", "/api/v1/repos", Some(&w.alice), Some(&body));
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let (page, new) = ("/acme/-/ci", "/acme/-/ci/values/secrets");
    // It starts without a choice, and a mistake keeps the one that was made.
    let r = submit(
        &mut alice,
        page,
        new,
        &[("name", "KEY"), ("value", SECRET), ("to", "chosen")],
    );
    assert_eq!(r.status, 422);
    assert!(r.body.contains("id=\"secret-repos-error\""), "{}", r.body);
    let ticked = "name=\"repo\" value=\"two\" checked";
    assert!(!r.body.contains("name=\"repo\" value=\"two\" checked"));
    let wrong = [
        ("name", "KEY"),
        ("value", ""),
        ("to", "chosen"),
        ("repo", "two"),
    ];
    let r = submit(&mut alice, page, new, &wrong);
    assert!(r.status == 422 && r.body.contains(ticked), "{}", r.body);

    let fields = [
        ("name", "KEY"),
        ("value", SECRET),
        ("to", "chosen"),
        ("repo", "two"),
    ];
    send(&mut alice, page, "/values/secrets", &fields);
    assert!(get(&mut alice, page).contains("1 repository"));
    let one = "/acme/-/ci/values/secrets/KEY";
    let shown = get(&mut alice, one);
    assert!(
        shown.contains(ticked) && !shown.contains("hunter2"),
        "{shown}"
    );
    let sealed = "SELECT encode(value_enc, 'hex') FROM ci_secrets";
    let before = w.s.db.query_one(sealed);
    // Only the choice changes, then only the value.
    let both = [
        ("to", "chosen"),
        ("repo", "one"),
        ("repo", "two"),
        ("value", ""),
    ];
    let r = submit(&mut alice, one, one, &both);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(w.s.db.query_one(sealed), before);
    assert!(get(&mut alice, page).contains("2 repositories"));
    send(
        &mut alice,
        page,
        "/values/secrets",
        &[("name", "KEY"), ("value", "x"), ("to", "chosen")],
    );
    assert_ne!(w.s.db.query_one(sealed), before);
    assert!(get(&mut alice, page).contains("2 repositories"));

    let mut bob = w.s.login("bob", PASSWORD);
    assert_eq!(bob.get(one).status, 404);
    let r = submit(&mut bob, "/-/settings/profile", one, &both);
    assert_eq!(r.status, 404);
    assert_eq!(alice.get("/acme/-/ci/values/secrets/OTHER").status, 404);
}

#[test]
fn conf_ci_03_changes_ask_for_the_password_again() {
    let w = World::start_with(CONFIG);
    let mut alice = w.s.login("alice", PASSWORD);
    get(&mut alice, PAGE);
    w.s.db.execute("UPDATE sessions SET sudo_until = NULL");
    // Looking at it is no change.
    get(&mut alice, PAGE);
    let value = [("name", "KEY"), ("value", SECRET)];
    for (rest, fields) in [
        ("/runners", &[][..]),
        ("/values/secrets", &value),
        ("/values/variables", &value),
        ("", &[("auto_approve", "none"), ("bots", "always")]),
    ] {
        let r = submit(&mut alice, PAGE, &format!("{PAGE}{rest}"), fields);
        assert_eq!(r.status, 303, "{rest}: {}", r.body);
        let to = r.header("location").unwrap();
        assert!(to.starts_with("/-/sudo"), "{rest}: {to}");
        assert!(!r.body.contains("slath_reg_"));
    }
    let nothing = "SELECT ((SELECT count(*) FROM ci_secrets) + (SELECT count(*) FROM ci_variables)
        + (SELECT count(*) FROM runner_registrations)
        + (SELECT count(*) FROM repositories WHERE trust_bot_runs <> 'never'))::text";
    assert_eq!(w.s.db.query_one(nothing), "0");
}
