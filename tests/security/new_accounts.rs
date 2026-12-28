// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What accounts that strangers have made lately can make within a day.

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, create_token, submit};
use slath_tests::server::{DEMO, PASSWORD, TestServer};

const LIMITS: &str = "[limits]\nnew_account_items_per_day = 2\nnew_account_comments_per_day = 3\n\
                      new_account_repositories_per_day = 2\n";

/// alice's public repository, on a server where anybody can make an account.
fn start() -> TestServer {
    let open = [("SLATH__AUTH__REGISTRATION", "open")];
    let s = TestServer::start_opts(&[DEMO], LIMITS, &open);
    s.db.execute("UPDATE repositories SET visibility = 'public'");
    s
}

/// Makes an account with the form, and a token for it.
fn register(s: &TestServer, name: &str, page: &str) -> String {
    let mut c: Client = s.client();
    let email = format!("{name}@example.org");
    let invite = page.split_once("invite=").map_or("", |(_, token)| token);
    let fields = [
        ("username", name),
        ("email", email.as_str()),
        ("password", PASSWORD),
        ("confirm_password", PASSWORD),
        ("invite", invite),
    ];
    let r = submit(&mut c, page, page, &fields);
    assert_eq!(r.status, 303, "{}", r.body);
    token(&mut c)
}

fn token(c: &mut Client) -> String {
    let scopes = ["repo:write", "issues:write", "mrs:write", "user:write"];
    create_token(c, "t", &scopes)
}

fn post(s: &TestServer, token: &str, path: &str, body: &Value) -> Resp {
    let path = format!("/api/v1{path}");
    s.client().api("POST", &path, Some(token), Some(body))
}

fn made(s: &TestServer, token: &str, path: &str, body: &Value) {
    let r = post(s, token, path, body);
    assert_eq!(r.status, 201, "{path}: {}", r.body);
}

/// Fails unless it's refused because the account is new.
fn refused(s: &TestServer, token: &str, path: &str, body: &Value) -> Resp {
    let r = post(s, token, path, body);
    assert_eq!(r.status, 429, "{path}: {}", r.body);
    assert_eq!(r.json()["code"], "new_account", "{}", r.body);
    assert!(r.body.contains("Your account is new."), "{}", r.body);
    let wait: u64 = r.header("retry-after").unwrap().parse().unwrap();
    assert!((86_000..=86_400).contains(&wait), "{wait}");
    r
}

const ISSUES: &str = "/repos/alice/demo/issues";
const COMMENTS: &str = "/repos/alice/demo/issues/1/comments";

fn repo(name: &str) -> Value {
    json!({"name": name, "namespace": "nora", "visibility": "public"})
}

#[test]
fn conf_auth_08_a_new_account_makes_only_so_much_among_strangers() {
    let s = start();
    let nora = register(&s, "nora", "/-/register");
    let (issue, comment) = (json!({"title": "Hi"}), json!({"body": "Hello"}));
    made(&s, &nora, ISSUES, &issue);
    made(&s, &nora, ISSUES, &issue);
    let r = refused(&s, &nora, ISSUES, &issue);
    let says = "2 issues and merge requests a day until ";
    assert!(r.body.contains(says), "{}", r.body);
    // Comments are counted on their own, as are repositories.
    for _ in 0..3 {
        made(&s, &nora, COMMENTS, &comment);
    }
    refused(&s, &nora, COMMENTS, &comment);
    made(&s, &nora, "/repos", &repo("one"));
    let fork = json!({"namespace": "nora", "name": "two"});
    let r = post(&s, &nora, "/repos/alice/demo/forks", &fork);
    assert_eq!(r.status, 202, "{}", r.body);
    refused(&s, &nora, "/repos", &repo("three"));

    // A bot of nora's is no way around it.
    made(&s, &nora, "/user/bots", &json!({"username": "nora-bot"}));
    let mut web = s.login("nora", PASSWORD);
    let page = "/-/bots/nora-bot";
    let fields = [
        ("name", "job"),
        ("repos", "alice/demo"),
        ("scopes", "repo:read"),
        ("scopes", "issues:write"),
        ("expires", "30"),
    ];
    let r = submit(&mut web, page, &format!("{page}/tokens"), &fields);
    let at = r.body.find("slath_bot_").expect("the bot's token");
    let is_part = |c: &char| c.is_ascii_alphanumeric() || *c == '_';
    let bot: String = r.body[at..].chars().take_while(is_part).collect();
    refused(&s, &bot, ISSUES, &issue);

    // In repositories of their own, and where they have a role, nothing is
    // counted.
    for _ in 0..3 {
        made(&s, &nora, "/repos/nora/one/issues", &issue);
    }
    let mut alice = s.login("alice", PASSWORD);
    let owner = create_token(&mut alice, "t", &["repo:write"]);
    let path = "/api/v1/repos/alice/demo/collaborators/nora";
    let role = json!({"role": "read"});
    let r = s.client().api("PUT", path, Some(&owner), Some(&role));
    assert!(r.status < 300, "{}", r.body);
    made(&s, &nora, ISSUES, &issue);
    let r = s.client().api("DELETE", path, Some(&owner), None);
    assert!(r.status < 300, "{}", r.body);

    // On the page, too, it says why.
    let new = "/alice/demo/issues/new";
    let r = submit(&mut web, new, "/alice/demo/issues", &[("title", "Hi")]);
    assert_eq!(r.status, 429);
    assert!(r.body.contains("Your account is new."), "{}", r.body);

    // Tomorrow there's room again, and after three days no limit.
    s.db.execute("UPDATE new_account_use SET at = at - interval '1 day'");
    made(&s, &nora, ISSUES, &issue);
    made(&s, &nora, ISSUES, &issue);
    refused(&s, &nora, ISSUES, &issue);
    s.db.execute("UPDATE users SET created_at = created_at - interval '3 days'");
    for _ in 0..3 {
        made(&s, &nora, ISSUES, &issue);
    }
}

#[test]
fn conf_auth_08_accounts_that_somebody_vouched_for_have_no_such_limit() {
    let s = start();
    s.create_user("rosa", PASSWORD, true);
    s.create_user("bob", PASSWORD, false);
    let mut rosa = s.login("rosa", PASSWORD);
    let page = "/-/admin/invites";
    let r = submit(&mut rosa, page, page, &[]);
    let at = r.body.find("/-/register?invite=").expect("a link");
    let link: String = r.body[at..]
        .chars()
        .take_while(|c| !matches!(c, '"' | '<' | '&'))
        .collect();
    let invited = register(&s, "ivan", &link);
    let bob = token(&mut s.login("bob", PASSWORD));
    for token in [&invited, &bob] {
        for _ in 0..4 {
            made(&s, token, ISSUES, &json!({"title": "Hi"}));
        }
    }
    let made_by = "SELECT string_agg(n.name || ' ' || u.made_by, ', ' ORDER BY n.name)
                   FROM users u JOIN namespaces n ON n.id = u.namespace_id WHERE n.name <> 'alice'";
    assert_eq!(
        s.db.query_one(made_by),
        "bob admin, ivan invite, rosa admin"
    );
}

#[test]
fn conf_auth_08_issues_sent_together_stay_within_the_limit() {
    let s = start();
    let nora = register(&s, "nora", "/-/register");
    let issue = json!({"title": "Hi"});
    let statuses: Vec<u16> = std::thread::scope(|scope| {
        let send = || post(&s, &nora, ISSUES, &issue).status;
        let all: Vec<_> = (0..8).map(|_| scope.spawn(send)).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(statuses.iter().filter(|s| **s == 201).count(), 2);
    assert_eq!(statuses.iter().filter(|s| **s == 429).count(), 6);
}
