// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Waiting on, and review reminders (REVIEW-26): the mergeability API and
//! the readiness card name whom a merge request waits on and since when;
//! one reminder per age reaches the reviewer and the author, never twice,
//! and never anyone who can't read the repository.

use std::time::Duration;

use serde_json::{Value, json};
use slath_tests::http::{create_repo, create_token, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestRepo, TestServer};

const APP: TestRepo = TestRepo {
    namespace: "acme",
    name: "app",
};

struct Setup {
    s: TestServer,
    alice: String,
    bob: String,
    carol: String,
    n: i64,
}

impl Setup {
    fn call(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let r = self.s.client().api(
            method,
            &format!("/api/v1/repos/acme/app{path}"),
            Some(token),
            body.as_ref(),
        );
        let v = if r.body.is_empty() {
            Value::Null
        } else {
            r.json()
        };
        (r.status, v)
    }

    fn api(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.call(token, method, path, body);
        assert!(status < 300, "{method} {path}: {status} {v}");
        v
    }

    fn waiting_on(&self) -> Vec<(String, String, String)> {
        let m = self.api(
            &self.alice,
            "GET",
            &format!("/merge-requests/{}/mergeability", self.n),
            None,
        );
        m["waiting_on"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                let who = w["user"].as_str().or(w["team"].as_str()).unwrap();
                (
                    w["kind"].as_str().unwrap().to_owned(),
                    who.to_owned(),
                    w["since"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// `user`'s notification about the merge request: reason and unread.
    fn notice(&self, user: &str) -> Option<(String, bool)> {
        let row = self.s.db.query_one(&format!(
            "SELECT coalesce((SELECT n.reason || ' ' || n.unread FROM notifications n
                 JOIN users u ON u.id = n.user_id JOIN namespaces s ON s.id = u.namespace_id
                 WHERE s.name = '{user}' AND n.subject_kind = 'merge_request'), '')"
        ));
        let (reason, unread) = row.split_once(' ')?;
        Some((reason.to_owned(), unread == "true"))
    }

    fn reminders(&self) -> Vec<String> {
        self.s
            .db
            .query_one(
                "SELECT coalesce(string_agg(entry || '@' || age_days, ',' ORDER BY entry), '')
                 FROM mr_review_reminders",
            )
            .split(',')
            .filter(|x| !x.is_empty())
            .map(|x| {
                // Entries name IDs; the tests compare kinds and ages.
                let (entry, age) = x.split_once('@').unwrap();
                format!("{}@{age}", entry.split(':').next().unwrap())
            })
            .collect()
    }

    /// Moves the pending request of `who` (a user or `org/team`) back by
    /// `days`.
    fn backdate(&self, who: &str, days: i64) {
        let sql = if let Some((_, team)) = who.split_once('/') {
            format!(
                "UPDATE mr_reviewers SET requested_at = now() - interval '{days} days'
                 WHERE team_id = (SELECT id FROM teams WHERE name = '{team}')"
            )
        } else {
            format!(
                "UPDATE mr_reviewers SET requested_at = now() - interval '{days} days'
                 WHERE user_id = (SELECT u.id FROM users u JOIN namespaces s
                                  ON s.id = u.namespace_id WHERE s.name = '{who}')"
            )
        };
        self.s.db.execute(&sql);
    }

    /// Marks every notification read.
    fn read_all(&self) {
        self.s.db.execute("UPDATE notifications SET unread = false");
    }
}

fn eventually(s: &TestServer, what: &str, mut f: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs() < 30, "{what}\n{}", s.log());
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn post(c: &mut slath_tests::http::Client, page: &str, action: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, action, fields);
    assert_eq!(r.status, 303, "{action}: {}", r.body);
}

/// The private repository acme/app, reminders swept every second. Bob,
/// carol, and frank write; dave reads and is the team acme/leads. Bob
/// opens a merge request.
fn setup() -> Setup {
    let s = TestServer::start_full(
        &[DEMO],
        "[maintenance]\nreview_reminder_interval = \"1s\"\n",
    );
    for u in ["bob", "carol", "dave", "frank"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    post(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(create_repo(&mut a, "acme", "app", "private").status, 303);
    post(
        &mut a,
        "/acme/-/members",
        "/acme/-/members",
        &[("username", "dave"), ("role", "member")],
    );
    post(
        &mut a,
        "/acme/-/teams",
        "/acme/-/teams",
        &[("name", "leads"), ("description", "")],
    );
    post(
        &mut a,
        "/acme/-/teams/leads",
        "/acme/-/teams/leads/members",
        &[("username", "dave")],
    );
    let alice = create_token(&mut a, "alice", &["repo:write", "mrs:write"]);
    let token = |u: &str| create_token(&mut s.login(u, PASSWORD), u, &["repo:write", "mrs:write"]);
    let mut u = Setup {
        bob: token("bob"),
        carol: token("carol"),
        alice,
        n: 0,
        s,
    };
    for (who, role) in [
        ("bob", "write"),
        ("carol", "write"),
        ("frank", "write"),
        ("dave", "read"),
    ] {
        u.api(
            &u.alice,
            "PUT",
            &format!("/collaborators/{who}"),
            Some(json!({"role": role})),
        );
    }
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let url = u.s.url(&APP);
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README"), "x\n").unwrap();
    git.ok(w, &["add", "."]);
    git.ok(w, &["commit", "-q", "-m", "init"]);
    git.ok(w, &["push", "-q", &url, "main"]);
    git.ok(w, &["switch", "-q", "-c", "topic"]);
    std::fs::write(w.join("a.txt"), "a\n").unwrap();
    git.ok(w, &["add", "."]);
    git.ok(w, &["commit", "-q", "-m", "Add a"]);
    git.ok(w, &["push", "-q", &url, "topic"]);
    let m = u.api(
        &u.bob,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "title": "Add a"})),
    );
    u.n = m["number"].as_i64().unwrap();
    u
}

#[test]
fn conf_review_26_waiting_on_names_the_reviewers_and_since_when() {
    let u = setup();
    assert!(u.waiting_on().is_empty());
    u.api(
        &u.bob,
        "PUT",
        &format!("/merge-requests/{}/reviewers", u.n),
        Some(json!({"reviewers": ["carol", "acme/leads"]})),
    );
    u.s.db.execute(
        "UPDATE mr_reviewers SET requested_at = CASE WHEN team_id IS NULL
             THEN timestamptz '2026-03-01T08:00:00Z' ELSE timestamptz '2026-03-02T09:30:00Z' END",
    );
    assert_eq!(
        u.waiting_on(),
        [
            (
                "reviewer".into(),
                "carol".into(),
                "2026-03-01T08:00:00Z".into()
            ),
            (
                "reviewer".into(),
                "acme/leads".into(),
                "2026-03-02T09:30:00Z".into()
            ),
        ]
    );
    // The card shows them at the top, with how long.
    let page =
        u.s.login("alice", PASSWORD)
            .get(&format!("/acme/app/merge-requests/{}", u.n))
            .body;
    assert_eq!(page.matches(r#"<li class="wait-chip"#).count(), 2, "{page}");
    assert!(page.contains(r#"<a href="/acme/-/teams/leads">acme/leads</a>"#));

    // A request for changes blocks it: carol is done, the author's turn
    // starts with her review.
    let (status, r) = u.call(
        &u.carol,
        "POST",
        &format!("/merge-requests/{}/reviews", u.n),
        Some(json!({"verdict": "request_changes", "body": "Not yet."})),
    );
    assert!(status < 300, "{r}");
    let w = u.waiting_on();
    assert_eq!(
        w.iter()
            .map(|(k, who, _)| (k.as_str(), who.as_str()))
            .collect::<Vec<_>>(),
        [("reviewer", "acme/leads"), ("author", "bob")]
    );
    // Asked again (removed, then requested), carol waits again from now.
    for reviewers in [json!(["acme/leads"]), json!(["carol", "acme/leads"])] {
        u.api(
            &u.bob,
            "PUT",
            &format!("/merge-requests/{}/reviewers", u.n),
            Some(json!({"reviewers": reviewers})),
        );
    }
    let w = u.waiting_on();
    let carol = w.iter().find(|(_, who, _)| who == "carol").unwrap();
    assert!(carol.2.as_str() > "2026-03-01T08:00:00Z", "{w:?}");

    // A draft waits on nobody.
    u.api(
        &u.bob,
        "PATCH",
        &format!("/merge-requests/{}", u.n),
        Some(json!({"draft": true})),
    );
    assert!(u.waiting_on().is_empty());
}

#[test]
fn conf_review_26_reminders_go_once_per_age_and_only_to_readers() {
    let u = setup();
    u.api(
        &u.bob,
        "PUT",
        &format!("/merge-requests/{}/reviewers", u.n),
        Some(json!({"reviewers": ["carol", "frank", "acme/leads"]})),
    );
    // Frank can't read the repository any more when his reminder is due.
    u.api(&u.alice, "DELETE", "/collaborators/frank", None);
    u.read_all();
    for who in ["carol", "frank", "acme/leads"] {
        u.backdate(who, 3);
    }
    eventually(&u.s, "reminders for the 2-day age", || {
        u.reminders() == ["team@2", "user@2", "user@2"]
            && u.notice("carol") == Some(("review_reminder".into(), true))
            && u.notice("dave") == Some(("review_reminder".into(), true))
            && u.notice("bob") == Some(("review_reminder".into(), true))
    });
    // Frank gets no reminder (whether his review request reached him
    // depends on when he lost access).
    assert_ne!(
        u.notice("frank").map(|(reason, _)| reason).as_deref(),
        Some("review_reminder")
    );
    // Never twice for the same age.
    u.read_all();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(u.reminders(), ["team@2", "user@2", "user@2"]);
    assert_eq!(u.notice("carol"), Some(("review_reminder".into(), false)));

    // Past the last age: one more, the 7-day one.
    u.backdate("carol", 8);
    eventually(&u.s, "the 7-day reminder", || {
        u.notice("carol") == Some(("review_reminder".into(), true))
    });
    assert_eq!(u.reminders().len(), 4, "{:?}", u.reminders());

    // Reminders off: nothing more, whatever waits.
    u.api(
        &u.alice,
        "PATCH",
        "",
        Some(json!({"review_reminder_days": []})),
    );
    u.read_all();
    u.backdate("acme/leads", 9);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(u.notice("dave"), Some(("review_reminder".into(), false)));
    assert_eq!(u.reminders().len(), 4);
}

#[test]
fn conf_review_26_reminder_ages_are_checked() {
    let u = setup();
    let repo = u.api(&u.alice, "GET", "", None);
    assert_eq!(repo["review_reminder_days"], json!([2, 7]));
    for bad in [
        json!([7, 2]),
        json!([0]),
        json!([61]),
        json!([1, 2, 3, 4]),
        json!([2, 2]),
    ] {
        let (status, body) = u.call(
            &u.alice,
            "PATCH",
            "",
            Some(json!({"review_reminder_days": bad})),
        );
        assert_eq!(status, 422, "{bad}: {body}");
    }
    // Writers don't change settings.
    let (status, _) = u.call(
        &u.bob,
        "PATCH",
        "",
        Some(json!({"review_reminder_days": [1]})),
    );
    assert_eq!(status, 403);
    let repo = u.api(
        &u.alice,
        "PATCH",
        "",
        Some(json!({"review_reminder_days": [1, 3, 30]})),
    );
    assert_eq!(repo["review_reminder_days"], json!([1, 3, 30]));

    // The settings form takes the text, and says what's wrong.
    let mut a = u.s.login("alice", PASSWORD);
    let page = "/acme/app/settings/general";
    let r = submit(
        &mut a,
        page,
        "/acme/app/settings/merge-requests",
        &[
            ("stalled_after_days", "14"),
            ("review_reminder_days", "2, 7"),
        ],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(a.get(page).body.contains(r#"value="2, 7""#));
    let r = submit(
        &mut a,
        page,
        "/acme/app/settings/merge-requests",
        &[
            ("stalled_after_days", "14"),
            ("review_reminder_days", "7, 2"),
        ],
    );
    assert!(
        r.body
            .contains("List the ages from the shortest, each once."),
        "{}",
        r.body
    );
}
