// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reporting content to the administrators of the instance.

use std::time::Duration;

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, create_repo, create_token, submit};
use slath_tests::server::{DEMO, PASSWORD, TestServer};
use slath_tests::smtp::SmtpServer;

const LIST: &str = "/-/admin/reported";
const SPAM: &str = "Cheap watches at https://watches.example";

/// alice's public repository, where eve advertises in a comment on the
/// issue. rosa is an administrator.
struct World {
    s: TestServer,
    alice: String,
    eve: String,
    /// eve's comment.
    comment: String,
}

impl World {
    fn start(config: &str) -> Self {
        let open = [("SLATH__AUTH__REGISTRATION", "open")];
        let s = TestServer::start_opts(&[], config, &open);
        for name in ["alice", "bob", "eve"] {
            s.create_user(name, PASSWORD, false);
        }
        s.create_user("rosa", PASSWORD, true);
        s.db.execute("UPDATE users SET email_verified = true");
        create_repo(&mut s.login("alice", PASSWORD), "alice", "demo", "public");
        let token = |who: &str| {
            let scopes = ["repo:write", "issues:write", "mrs:write"];
            create_token(&mut s.login(who, PASSWORD), who, &scopes)
        };
        let (alice, eve) = (token("alice"), token("eve"));
        let mut w = Self {
            s,
            alice,
            eve,
            comment: String::new(),
        };
        w.done(&w.alice, "POST", "/issues", json!({"title": "It's loud"}));
        let comment = json!({"body": SPAM});
        let made = w.done(&w.eve, "POST", "/issues/1/comments", comment);
        w.comment = made["id"].as_str().unwrap().to_owned();
        w
    }

    fn api(&self, token: &str, method: &str, path: &str, body: Value) -> Resp {
        let path = format!("/api/v1/repos/alice/demo{path}");
        let body = (!body.is_null()).then_some(&body);
        self.s.client().api(method, &path, Some(token), body)
    }

    fn done(&self, token: &str, method: &str, path: &str, body: Value) -> Value {
        let r = self.api(token, method, path, body);
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        serde_json::from_str(&r.body).unwrap_or(Value::Null)
    }

    fn of_comment(&self) -> String {
        format!("/-/report/comment/{}", self.comment)
    }

    fn count(&self, query: &str) -> String {
        let query = format!("SELECT count(*)::text FROM {query}");
        self.s.db.query_one(&query)
    }
}

fn report(c: &mut Client, page: &str, reason: &str, note: &str) -> Resp {
    submit(c, page, page, &[("reason", reason), ("note", note)])
}

#[test]
fn conf_auth_08_administrators_see_reported_text_as_it_was() {
    let smtp = SmtpServer::start();
    let w = World::start(&smtp.config());
    let mut bob = w.s.login("bob", PASSWORD);
    let page = w.of_comment();
    assert!(bob.get("/alice/demo/issues/1").body.contains(&page));
    let sent = report(&mut bob, &page, "spam", "In #2, too");
    assert_eq!(sent.status, 303, "{}", sent.body);
    let sent = bob.get(sent.header("location").unwrap());
    assert!(sent.body.contains("Report sent."), "{}", sent.body);
    // The email says where to look, not what was written or by whom.
    let mail = smtp.wait_for_text(LIST, Duration::from_secs(20));
    assert!(mail.to.iter().any(|to| to.contains("rosa")), "{mail:?}");
    for secret in ["watches", "eve", "bob", "alice"] {
        assert!(!mail.data.contains(secret), "{}", mail.data);
    }

    // What eve does afterwards changes nothing about it.
    let path = format!("/issues/comments/{}", w.comment);
    w.done(&w.eve, "PATCH", &path, json!({"body": "Nice issue!"}));
    let mut rosa = w.s.login("rosa", PASSWORD);
    let seen = rosa.get(LIST).body;
    assert!(seen.contains(SPAM) && !seen.contains("Nice issue!"));
    assert!(seen.contains("In #2, too"), "{seen}");
    let at = format!("/alice/demo/issues/1#comment-{}", w.comment);
    assert!(seen.contains(&at), "{seen}");
    // It's shown as text: nothing in it is a link.
    assert!(!seen.contains("href=\"https://watches"), "{seen}");
    w.done(&w.eve, "DELETE", &path, Value::Null);
    assert!(rosa.get(LIST).body.contains(SPAM));
    assert_eq!(bob.get(&page).status, 404);

    // A second one about something else on the same day: no second email.
    let r = report(&mut bob, &account(&w, "eve"), "abuse", "");
    assert_eq!(r.status, 303, "{}", r.body);
    let mails = |m: &slath_tests::smtp::Received| m.data.contains(LIST);
    assert_eq!(w.count("content_reports WHERE told_at IS NULL"), "1");
    assert_eq!(smtp.messages().iter().filter(|m| mails(m)).count(), 1);

    // Only administrators see them, and only they resolve them.
    let first = "SELECT id::text FROM content_reports WHERE kind = 'comment'";
    let resolve = format!("{LIST}/{}/resolve", w.s.db.query_one(first));
    for name in ["bob", "eve", "alice"] {
        let mut c = w.s.login(name, PASSWORD);
        assert_eq!(c.get(LIST).status, 404, "{name}");
        let r = submit(&mut c, "/-/settings/profile", &resolve, &[("note", "")]);
        assert_eq!(r.status, 404, "{name}: {}", r.body);
    }
    assert_eq!(w.s.client().get(LIST).status, 404);
    let r = submit(&mut rosa, LIST, &resolve, &[("note", "Warned eve")]);
    assert_eq!(r.status, 303, "{}", r.body);
    let open = rosa.get(LIST).body;
    assert!(!open.contains(SPAM), "{open}");
    let resolved = rosa.get(&format!("{LIST}?state=resolved")).body;
    assert!(resolved.contains(SPAM), "{resolved}");
    let audit = "SELECT data->>'note' FROM audit_events WHERE action = 'content_report.resolve'";
    assert_eq!(w.s.db.query_one(audit), "Warned eve");
    // It's resolved once.
    let r = submit(&mut rosa, LIST, &resolve, &[("note", "")]);
    assert_eq!(r.status, 404);
}

fn account(w: &World, name: &str) -> String {
    let id = w.s.db.query_one(&format!(
        "SELECT u.id::text FROM users u JOIN namespaces n ON n.id = u.namespace_id
         WHERE n.name = '{name}'"
    ));
    format!("/-/report/account/{id}")
}

#[test]
fn conf_auth_08_reports_about_the_same_thing_stand_together() {
    let w = World::start("[limits]\ncontent_reports_per_day = 2\n");
    let mut bob = w.s.login("bob", PASSWORD);
    let mut alice = w.s.login("alice", PASSWORD);
    let page = w.of_comment();
    // What's missing is said, and what was entered stays.
    let r = report(&mut bob, &page, "", "Look at this");
    assert_eq!(r.status, 422);
    assert!(r.body.contains("Choose what&#39;s wrong with it."));
    assert!(r.body.contains("Look at this"));
    let r = report(&mut bob, &page, "other", " ");
    assert_eq!(r.status, 422);

    assert_eq!(report(&mut bob, &page, "abuse", "").status, 303);
    // Saying something else about it changes the same report.
    let r = report(&mut bob, &page, "spam", "It's an advertisement");
    assert_eq!(r.status, 303);
    assert_eq!(report(&mut alice, &page, "spam", "").status, 303);
    assert_eq!(w.count("content_reports"), "2");
    let mut rosa = w.s.login("rosa", PASSWORD);
    let seen = rosa.get(LIST).body;
    assert_eq!(seen.matches(SPAM).count(), 1, "{seen}");
    assert!(seen.contains("It&#39;s an advertisement"), "{seen}");

    // Two things a day, not reports.
    assert_eq!(
        report(&mut bob, &account(&w, "eve"), "abuse", "").status,
        303
    );
    let r = report(&mut bob, &account(&w, "alice"), "abuse", "");
    assert_eq!(r.status, 429, "{}", r.body);
    let wait: u64 = r.header("retry-after").unwrap().parse().unwrap();
    assert!((80_000..=86_400).contains(&wait), "{wait}");

    // Resolving takes both, and the copies go some time later.
    let first = "SELECT min(id::text) FROM content_reports WHERE kind = 'comment'";
    let resolve = format!("{LIST}/{}/resolve", w.s.db.query_one(first));
    let r = submit(&mut rosa, LIST, &resolve, &[("note", "")]);
    assert_eq!(r.status, 303);
    assert_eq!(w.count("content_reports WHERE resolved_at IS NULL"), "1");
}

#[test]
fn conf_auth_08_only_what_one_can_read_is_reported() {
    let w = World::start("");
    let mut bob = w.s.login("bob", PASSWORD);
    let id = |query: &str| w.s.db.query_one(&format!("SELECT id::text FROM {query}"));
    let issue = format!("/-/report/issue/{}", id("issues"));
    let repo = format!("/-/report/repository/{}", id("repositories"));
    for page in [&issue, &repo, &w.of_comment()] {
        assert_eq!(bob.get(page).status, 200, "{page}");
    }
    // An ID of something else is nothing.
    let as_issue = format!("/-/report/issue/{}", w.comment);
    assert_eq!(bob.get(&as_issue).status, 404);
    assert_eq!(bob.get("/-/report/issue/1").status, 404);
    // Visitors sign in first.
    let r = w.s.client().get(&issue);
    assert_eq!(r.status, 401, "{}", r.body);
    assert!(r.body.contains("Sign in to continue"), "{}", r.body);

    // What a moderator has hidden is there for moderators only, and what's
    // private for those who see it.
    w.s.db.execute("UPDATE comments SET hidden_at = now()");
    assert_eq!(bob.get(&w.of_comment()).status, 404);
    let mut alice = w.s.login("alice", PASSWORD);
    assert_eq!(alice.get(&w.of_comment()).status, 200);
    w.done(&w.alice, "PATCH", "", json!({"visibility": "private"}));
    for page in [&issue, &repo] {
        assert_eq!(bob.get(page).status, 404, "{page}");
        let r = report_blind(&mut bob, page);
        assert_eq!(r.status, 404, "{page}: {}", r.body);
    }
    assert_eq!(w.count("content_reports"), "0");
}

/// Reports something whose page isn't there.
fn report_blind(c: &mut Client, page: &str) -> Resp {
    submit(c, "/-/settings/profile", page, &[("reason", "spam")])
}

#[test]
fn conf_auth_08_a_team_that_knows_each_other_sees_no_reporting() {
    let s = TestServer::start_with(&[DEMO]);
    s.create_user("bob", PASSWORD, false);
    s.db.execute("UPDATE repositories SET visibility = 'public'");
    let mut alice = s.login("alice", PASSWORD);
    let token = create_token(&mut alice, "t", &["issues:write"]);
    let issue = json!({"title": "It's loud"});
    let path = "/api/v1/repos/alice/demo/issues";
    let r = s.client().api("POST", path, Some(&token), Some(&issue));
    assert_eq!(r.status, 201, "{}", r.body);
    let mut bob = s.login("bob", PASSWORD);
    for page in ["/alice", "/alice/demo", "/alice/demo/issues/1"] {
        let r = bob.get(page);
        assert_eq!(r.status, 200, "{page}");
        assert!(!r.body.contains("/-/report/"), "{page}");
    }
}
