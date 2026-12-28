// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Private reports of security problems: who sees one, on every
//! surface, and what becomes of one that's published.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, create_repo, create_token, multipart, submit};
use slath_tests::server::{PASSWORD, TestServer};
use slath_tests::smtp::SmtpServer;

const REPORTS: &str = "/alice/shop/reports";
/// In every text of a report.
const MARK: &str = "zanzibar";

/// alice's public repository, where maya maintains, will writes, and anybody
/// else only reads: rita, who finds a problem, sam, and eve.
struct World {
    s: TestServer,
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs() < 30, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl World {
    fn start(config: &str) -> Self {
        let s = TestServer::start_full(&[], config);
        for name in ["alice", "maya", "will", "rita", "sam", "eve"] {
            s.create_user(name, PASSWORD, false);
        }
        s.db.execute("UPDATE users SET email_verified = true");
        let mut alice = s.login("alice", PASSWORD);
        create_repo(&mut alice, "alice", "shop", "public");
        let access = "/alice/shop/settings/access";
        for (name, role) in [("maya", "maintain"), ("will", "write")] {
            let fields = [("username", name), ("role", role)];
            assert_eq!(submit(&mut alice, access, access, &fields).status, 303);
        }
        Self { s }
    }

    /// The same, with private reports turned on.
    fn turned_on(config: &str) -> Self {
        let w = Self::start(config);
        w.turn("on");
        w
    }

    fn turn(&self, to: &str) {
        let page = "/alice/shop/settings/general";
        let form = "/alice/shop/settings/private-reports";
        let fields = [("on", "1")];
        let fields = if to == "on" { &fields[..] } else { &[] };
        let r = submit(&mut self.web("alice"), page, form, fields);
        assert_eq!(r.status, 303, "{}", r.body);
    }

    fn web(&self, who: &str) -> Client {
        self.s.login(who, PASSWORD)
    }

    fn token(&self, who: &str, scopes: &[&str]) -> String {
        create_token(&mut self.web(who), who, scopes)
    }

    fn api(&self, token: &str, method: &str, path: &str, body: &Value) -> Resp {
        let path = format!("/api/v1/repos/alice/shop{path}");
        let body = (!body.is_null()).then_some(body);
        self.s.client().api(method, &path, Some(token), body)
    }

    /// Files one with the form, and returns its address.
    fn filed(&self, by: &mut Client) -> String {
        let fields = [
            ("title", "Prices of zanzibar"),
            ("body", "See zanzibar in #1, @will and @maya."),
        ];
        let r = submit(by, "/alice/shop/reports/new", REPORTS, &fields);
        assert_eq!(r.status, 303, "{}", r.body);
        let path = r.header("location").unwrap().to_owned();
        assert!(path.starts_with(REPORTS), "{path}");
        path
    }

    /// Adds a file to a report with a token of `scopes`, and returns its
    /// address.
    fn file(&self, token: &str, report: &str) -> String {
        let (kind, body) = multipart(&[("file", Some("zanzibar.txt"), MARK.as_bytes())]);
        let auth = format!("Bearer {token}");
        let path = format!("/api/v1/repos{report}/files");
        let headers = [("authorization", auth.as_str())];
        let mut c = self.s.client();
        let r = c.request("POST", &path, &headers, Some((&kind, body)));
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["url"].as_str().unwrap().to_owned()
    }

    fn audit(&self, action: &str) -> String {
        self.s.db.query_one(&format!(
            "SELECT coalesce(string_agg(e::text || ' by ' || n.name, ' '), '')
             FROM audit_events e JOIN users u ON u.id = e.actor_id
             JOIN namespaces n ON n.id = u.namespace_id WHERE action = '{action}'"
        ))
    }
}

/// Publishes a report as somebody who has just read what will be public.
fn publish(c: &mut Client, report: &str) -> Resp {
    let page = c.get(&format!("{report}/publish")).body;
    let version = version_on(&page);
    post(c, report, "/publish", &[("version", &version)])
}

/// The version of the report that a page is about to publish.
fn version_on(page: &str) -> String {
    let field = "name=\"version\" value=\"";
    let at = page.find(field).unwrap_or_else(|| panic!("{page}")) + field.len();
    page[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect()
}

/// Posts a form that's on another page than the answer.
fn post(c: &mut Client, page: &str, form: &str, fields: &[(&str, &str)]) -> Resp {
    submit(c, page, &format!("{page}{form}"), fields)
}

#[test]
fn conf_issue_04_they_are_off_until_an_administrator_turns_them_on() {
    let w = World::start("");
    let new = "/alice/shop/reports/new";
    let mut rita = w.web("rita");
    let token = w.token("rita", &["reports:write"]);
    let report = json!({"title": MARK});
    let offered = |rita: &mut Client| rita.get("/alice/shop/issues/new").body.contains(new);

    assert!(!offered(&mut rita));
    assert_eq!(rita.get(new).status, 404);
    assert_eq!(w.api(&token, "POST", "/reports", &report).status, 404);
    // Neither a writer nor a maintainer decides about it.
    let setting = "/alice/shop/settings/general";
    for who in ["will", "maya"] {
        assert_eq!(w.web(who).get(setting).status, 404, "{who}");
    }
    let maya = w.token("maya", &["repo:write"]);
    let r = w.api(&maya, "PATCH", "", &json!({"private_reports": true}));
    assert_eq!(r.status, 403, "{}", r.body);

    w.turn("on");
    assert!(offered(&mut rita));
    assert_eq!(rita.get(new).status, 200);
    let path = w.filed(&mut rita);
    assert!(w.audit("reports.enabled").contains("alice"));

    // Off again, there are no new ones, but the old one goes on.
    let alice = w.token("alice", &["repo:write"]);
    let r = w.api(&alice, "PATCH", "", &json!({"private_reports": false}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["private_reports"], false);
    assert!(!offered(&mut rita));
    assert_eq!(w.api(&token, "POST", "/reports", &report).status, 404);
    let r = post(&mut rita, &path, "/comments", &[("body", "Still there?")]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(w.web("maya").get(REPORTS).status, 200);
}

#[test]
fn conf_issue_04_nobody_else_finds_one_anywhere() {
    let smtp = SmtpServer::start();
    let config = "[webhooks]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";
    let w = World::turned_on(&format!("{}{config}", smtp.config()));
    let mut alice = w.web("alice");
    let owner = w.token("alice", &["repo:write", "issues:write"]);
    let events = ["issue", "issue_comment", "repo"];
    let hook = json!({"url": "http://127.0.0.1:9/", "events": events});
    let r = w.api(&owner, "POST", "/webhooks", &hook);
    assert!(r.status < 300, "{}", r.body);
    let issue = json!({"title": "An ordinary issue"});
    assert_eq!(w.api(&owner, "POST", "/issues", &issue).status, 201);

    let mut rita = w.web("rita");
    let report = w.filed(&mut rita);
    let r = post(
        &mut rita,
        &report,
        "/comments",
        &[("body", "More zanzibar")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let comment = r
        .header("location")
        .unwrap()
        .split_once("#comment-")
        .unwrap();
    let comment = comment.1.to_owned();
    let file = w.file(&w.token("rita", &["reports:write"]), &report);

    // Those who may see it: the reporter, the owner, and the maintainer.
    for who in ["rita", "alice", "maya"] {
        let mut c = w.web(who);
        for path in [REPORTS, &report, &file] {
            let r = c.get(path);
            assert_eq!(r.status, 200, "{who} {path}");
            assert!(r.body.contains(MARK), "{who} {path}");
        }
        let r = c.get(&file);
        assert_eq!(r.header("cache-control"), Some("private, no-store"));
        assert!(c.get("/alice/shop/issues").body.contains(REPORTS));
    }
    // Reading the report has marked what there was about it as read.
    wait_until("the maintainer's inbox", || {
        let page = w.web("maya").get("/-/notifications?all=true").body;
        page.contains(MARK) && page.contains(&report)
    });

    // To others, its addresses are like those of one that never existed.
    let nothing = "0192f1a2-3b4c-7d5e-8f60-718293a4b5c6";
    let id = report.rsplit('/').next().unwrap();
    let all = [
        "repo:write",
        "issues:write",
        "mrs:write",
        "user:read",
        "reports:write",
    ];
    for who in ["will", "eve", "sam"] {
        let mut c = w.web(who);
        let token = w.token(who, &all);
        let pages = [
            report.clone(),
            file.clone(),
            format!("{report}/edit"),
            format!("{report}/publish"),
            format!("{report}/comments/{comment}/edit"),
        ];
        for path in &pages {
            let (got, missing) = (c.get(path), c.get(&path.replace(id, nothing)));
            assert_eq!((got.status, missing.status), (404, 404), "{who} {path}");
        }
        for form in ["/comments", "/edit", "/state", "/people", "/publish"] {
            let fields = [("body", "Hi"), ("reason", "fixed"), ("name", who)];
            let r = submit(
                &mut c,
                "/alice/shop/issues/new",
                &format!("{report}{form}"),
                &fields,
            );
            assert_eq!(r.status, 404, "{who} {form}: {}", r.body);
        }
        for path in [format!("/reports/{id}"), format!("/reports/{id}/comments")] {
            assert_eq!(
                w.api(&token, "GET", &path, &Value::Null).status,
                404,
                "{who} {path}"
            );
        }
        let list = w.api(&token, "GET", "/reports", &Value::Null).json();
        assert_eq!(list["items"], json!([]), "{who}");

        for path in [
            REPORTS,
            "/alice/shop",
            "/alice/shop/issues",
            "/alice/shop/issues?state=all",
            "/alice/shop/issues/1",
            "/-/notifications?all=true",
            "/-/search?q=zanzibar",
            "/-/search?q=zanzibar&type=issues",
            "/-/ui/references?repo=alice/shop&kind=item&q=zanz",
            "/-/ui/references?repo=alice/shop&kind=item&q=%23",
            "/rita",
            "/alice",
            "/",
        ] {
            let r = c.get(path);
            assert!(r.status < 500, "{who} {path}");
            // The search shows what was searched for, and only that.
            let found = r
                .body
                .replace("value=\"zanzibar\"", "")
                .replace("“zanzibar”", "");
            assert!(!found.contains("Prices of"), "{who} {path}: {found}");
            assert!(!found.contains(&report), "{who} {path}: {found}");
        }
        for path in [
            "/api/v1/search?q=zanzibar",
            "/api/v1/notifications?all=true",
        ] {
            let r = w.s.client().api("GET", path, Some(&token), None);
            assert!(!r.body.contains("Prices of"), "{who} {path}: {}", r.body);
        }
    }
    assert_eq!(w.s.client().get(&report).status, 401, "asks to sign in");

    // An issue that it names doesn't say so, and no number is missing.
    let next = w.api(&owner, "POST", "/issues", &issue).json();
    assert_eq!(next["number"], 2);

    // Emails say that there's something, and nothing about it. Webhooks and
    // everything else that's stored about issues have none of it.
    let to = |who: &str| {
        let found = smtp.messages();
        let at = format!("{who}@");
        found
            .into_iter()
            .find(|m| m.to.iter().any(|to| to.contains(&at)) && m.data.contains("/reports/"))
    };
    wait_until("an email to the maintainer", || to("maya").is_some());
    let email = to("maya").unwrap();
    assert!(email.data.contains(id), "{}", email.data);
    for m in smtp.messages() {
        assert!(!m.data.contains("Prices of"), "{}", m.data);
        assert!(!m.data.to_lowercase().contains(MARK), "{}", m.data);
        assert!(
            !m.to
                .iter()
                .any(|to| to.contains("will@") && m.data.contains(id))
        );
    }
    for table in [
        "issues",
        "comments",
        "timeline_events",
        "attachments",
        "webhook_deliveries",
        "audit_events",
        "notifications",
        "jobs",
    ] {
        let sql = format!("SELECT count(*)::text FROM {table} t WHERE t::text ILIKE '%zanzibar%'");
        assert_eq!(w.s.db.query_one(&sql), "0", "{table}");
    }
    assert!(!w.s.log().contains(MARK));
    assert!(
        alice
            .get("/alice/shop/issues")
            .body
            .contains("Private reports")
    );
}

#[test]
fn conf_issue_04_a_token_needs_the_scope_for_reports() {
    let w = World::turned_on("");
    let report = w.filed(&mut w.web("rita"));
    let id = report.rsplit('/').next().unwrap();
    let get = |token: &str| w.api(token, "GET", &format!("/reports/{id}"), &Value::Null);

    // An agent with a maintainer's token for everything else.
    let others = ["repo:write", "issues:write", "mrs:write", "user:write"];
    let without = w.token("maya", &others);
    assert_eq!(get(&without).status, 404);
    assert_eq!(w.api(&without, "GET", "/reports", &Value::Null).status, 404);
    let filed = w.api(&without, "POST", "/reports", &json!({"title": "x"}));
    assert_eq!(filed.status, 403, "{}", filed.body);
    wait_until("the maintainer's inbox", || {
        w.web("maya").get("/-/notifications").body.contains(MARK)
    });
    let mut inbox = w.s.client();
    let r = inbox.api("GET", "/api/v1/notifications", Some(&without), None);
    assert_eq!(r.json()["items"], json!([]), "{}", r.body);

    let with = w.token("maya", &["reports:write"]);
    let r = get(&with);
    assert_eq!(r.status, 200, "{}", r.body);
    let got = r.json();
    assert_eq!(got["title"], "Prices of zanzibar");
    assert_eq!(got["reporter"], "rita");
    assert_eq!(got["state"], "open");
    assert_eq!(got["untrusted_content"], true);
    assert_eq!(got["origin"], "outside_contributor", "{}", r.body);
    // A maintainer who corrects the title doesn't vouch for the text.
    let title = json!({"title": "The prices of zanzibar"});
    let r = w.api(&with, "PATCH", &format!("/reports/{id}"), &title);
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(get(&with).json()["origin"], "outside_contributor");

    // A bot files its own, and sees no other, whatever its role is.
    let args = "admin create-bot --owner alice --name scanner --token-scopes \
                reports:write,repo:read --repo alice/shop --output json";
    let args: Vec<&str> = args.split_whitespace().collect();
    let (ok, out, err) = w.s.slath(&args, None);
    assert!(ok, "{out}{err}");
    let bot: Value = serde_json::from_str(&out).unwrap();
    let bot = bot["token"].as_str().unwrap();
    let access = "/alice/shop/settings/access";
    let fields = [("username", "scanner"), ("role", "maintain")];
    let r = submit(&mut w.web("alice"), access, access, &fields);
    assert!(r.status < 500, "{}", r.body);
    assert_eq!(get(bot).status, 404);
    let made = w.api(
        bot,
        "POST",
        "/reports",
        &json!({"title": "Found by a scan"}),
    );
    assert_eq!(made.status, 201, "{}", made.body);
    let list = w.api(bot, "GET", "/reports", &Value::Null).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["items"][0]["title"], "Found by a scan");
    let list = w.api(&with, "GET", "/reports", &Value::Null).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 2, "{list}");
}

#[test]
fn conf_issue_04_maintainers_decide_who_else_sees_one() {
    let w = World::turned_on("");
    let (mut rita, mut maya, mut sam) = (w.web("rita"), w.web("maya"), w.web("sam"));
    let report = w.filed(&mut rita);
    let id = report.rsplit('/').next().unwrap();

    let name = [("name", "sam")];
    assert_eq!(post(&mut rita, &report, "/people", &name).status, 403);
    let r = post(&mut maya, &report, "/people", &[("name", "nobody-here")]);
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(sam.get(&report).status, 404);
    assert_eq!(post(&mut maya, &report, "/people", &name).status, 303);
    assert_eq!(sam.get(&report).status, 200);
    assert!(sam.get("/alice/shop/issues").body.contains(REPORTS));
    let r = post(&mut sam, &report, "/comments", &[("body", "I can see it")]);
    assert_eq!(r.status, 303, "{}", r.body);
    // Whoever was added neither changes nor closes it.
    for (form, fields) in [
        ("/edit", [("title", "Mine")]),
        ("/state", [("reason", "withdrawn")]),
        ("/state", [("reason", "fixed")]),
        ("/people", [("name", "eve")]),
        ("/publish", [("sure", "1")]),
    ] {
        let r = post(&mut sam, &report, form, &fields);
        assert_eq!(r.status, 403, "{form} {fields:?}: {}", r.body);
    }
    let r = post(&mut maya, &report, "/people/remove", &name);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(sam.get(&report).status, 404);
    assert!(!sam.get("/-/notifications?all=true").body.contains(MARK));
    for action in ["report.person_added", "report.person_removed"] {
        let entry = w.audit(action);
        assert!(
            entry.contains(id) && entry.contains("maya"),
            "{action}: {entry}"
        );
        assert!(!entry.contains(MARK), "{action}: {entry}");
    }

    // Somebody who can't read the repository can't be added, and whoever
    // loses access to it loses the report.
    assert_eq!(post(&mut maya, &report, "/people", &name).status, 303);
    let page = "/alice/shop/settings/general";
    let to = "/alice/shop/settings/visibility";
    let private = [("visibility", "private")];
    let r = submit(&mut w.web("alice"), page, to, &private);
    assert_eq!(r.status, 303, "{}", r.body);
    for who in [&mut sam, &mut rita] {
        assert_eq!(who.get(&report).status, 404);
    }
    let r = post(&mut maya, &report, "/people", &[("name", "eve")]);
    assert_eq!(r.status, 422, "{}", r.body);
}

#[test]
fn conf_issue_04_reporters_withdraw_and_maintainers_close() {
    let w = World::turned_on("");
    let (mut rita, mut maya) = (w.web("rita"), w.web("maya"));
    let report = w.filed(&mut rita);
    let state =
        |c: &mut Client, reason: &str| post(c, &report, "/state", &[("reason", reason)]).status;
    assert_eq!(state(&mut rita, "fixed"), 403);
    assert_eq!(state(&mut maya, "withdrawn"), 403);
    assert_eq!(state(&mut maya, "nonsense"), 400);
    assert_eq!(state(&mut rita, "withdrawn"), 303);
    assert!(rita.get(&report).body.contains("withdrew this"));
    assert_eq!(state(&mut rita, ""), 303);
    assert_eq!(state(&mut maya, "fixed"), 303);
    assert_eq!(state(&mut rita, ""), 403, "a maintainer has closed it");
    let page = maya.get(&report).body;
    assert!(page.contains("closed this as fixed"), "{page}");
    let closed = maya.get(&format!("{REPORTS}?state=closed")).body;
    assert!(
        closed.contains(MARK) && closed.contains("Fixed"),
        "{closed}"
    );
    assert!(!maya.get(REPORTS).body.contains(MARK));
}

#[test]
fn conf_issue_04_a_published_report_is_an_issue_with_its_history() {
    let w = World::turned_on("");
    let (mut rita, mut maya) = (w.web("rita"), w.web("maya"));
    let token = w.token("rita", &["reports:write"]);
    let report = w.filed(&mut rita);
    let file = w.file(&token, &report);
    for body in [
        format!("Look: [it]({file}), as #1 says"),
        "A slip of zanzibar".to_owned(),
    ] {
        let r = post(&mut rita, &report, "/comments", &[("body", &body)]);
        assert_eq!(r.status, 303, "{}", r.body);
        if body.starts_with("A slip") {
            let to = r
                .header("location")
                .unwrap()
                .split_once("#comment-")
                .unwrap();
            let form = format!("/comments/{}/delete", to.1);
            assert_eq!(post(&mut rita, &report, &form, &[]).status, 303);
        }
    }
    let renamed = [
        ("title", "Prices of zanzibar leak"),
        ("body", "Everybody saw them."),
    ];
    assert_eq!(post(&mut rita, &report, "/edit", &renamed).status, 303);
    assert_eq!(
        post(&mut maya, &report, "/people", &[("name", "sam")]).status,
        303
    );
    assert_eq!(
        post(&mut maya, &report, "/state", &[("reason", "fixed")]).status,
        303
    );

    let before = maya.get(&format!("{report}/publish")).body;
    for said in [
        "zanzibar.txt",
        "1 comment,",
        "everybody can see",
        "Its earlier title: “<bdi>Prices of zanzibar</bdi>”",
    ] {
        assert!(before.contains(said), "{said}: {before}");
    }
    assert_eq!(rita.get(&format!("{report}/publish")).status, 403);
    let owner = w.token("alice", &["issues:write"]);
    let other = w.api(&owner, "POST", "/issues", &json!({"title": "Other"}));
    assert_eq!(other.json()["number"], 1);
    assert_eq!(post(&mut rita, &report, "/publish", &[]).status, 403);
    let r = publish(&mut maya, &report);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(r.header("location"), Some("/alice/shop/issues/2"));

    // Everybody sees it now, without an account too.
    let mut anyone = w.s.client();
    let issue = anyone.get("/alice/shop/issues/2");
    assert_eq!(issue.status, 200);
    for said in [
        "Prices of zanzibar leak",
        "Everybody saw them.",
        "changed the title",
        "closed this as completed",
        "published this, which was a private report",
    ] {
        assert!(issue.body.contains(said), "{said}: {}", issue.body);
    }
    assert!(!issue.body.contains("A slip"), "{}", issue.body);
    assert!(!issue.body.contains("sam"), "{}", issue.body);
    let moved = file.replace(&report, "/alice/shop/attachments");
    let moved = moved.replace("/files/", "/").replace("//", "/");
    assert!(issue.body.contains(&moved), "{moved}: {}", issue.body);
    let r = anyone.get(&moved);
    assert_eq!((r.status, r.body.as_str()), (200, MARK));

    let named = anyone.get("/alice/shop/issues/1").body;
    assert!(named.contains("/alice/shop/issues/2"), "{named}");

    // The report's address leads there, for those who knew it.
    let r = rita.get(&report);
    assert_eq!(r.header("location"), Some("/alice/shop/issues/2"));
    assert_eq!(w.web("eve").get(&report).status, 404);
    let id = report.rsplit('/').next().unwrap();
    let late = json!({"body": "Late"});
    let r = w.api(&token, "POST", &format!("/reports/{id}/comments"), &late);
    assert_eq!(r.status, 409, "{}", r.body);
    let r = w.api(&token, "GET", &format!("/reports/{id}"), &Value::Null);
    assert_eq!(r.json()["issue"], 2, "{}", r.body);
    assert_eq!(r.json()["title"], "", "{}", r.body);
    assert!(w.audit("report.published").contains("maya"));
}

#[test]
fn conf_issue_04_nobody_publishes_what_they_have_not_seen() {
    let w = World::turned_on("");
    let (mut rita, mut maya) = (w.web("rita"), w.web("maya"));
    let token = w.token("rita", &["reports:write"]);
    let maintainer = w.token("maya", &["reports:write"]);
    let report = w.filed(&mut rita);
    let id = report.rsplit('/').next().unwrap();
    let version = || {
        let r = w.api(&maintainer, "GET", &format!("/reports/{id}"), &Value::Null);
        r.json()["version"].as_i64().unwrap()
    };
    let to = format!("/reports/{id}/publish");
    let refused = |body: Value| {
        let r = w.api(&maintainer, "POST", &to, &body);
        let code = r.json()["code"].as_str().unwrap_or_default().to_owned();
        (r.status, code)
    };
    assert_eq!(refused(json!({})).0, 422);
    // Whoever may not publish it learns nothing about its version.
    let r = w.api(&token, "POST", &to, &json!({"expected_version": 999}));
    assert_eq!(r.status, 403, "{}", r.body);

    // Everything that would be public counts: comments, their changes and
    // deletion, files, and the texts.
    let changed = (409, "report_changed".to_owned());
    let mut seen = version();
    let mut check = |what: &str| {
        let got = refused(json!({"expected_version": seen}));
        assert_eq!(got, changed, "after {what}");
        seen = version();
    };
    let r = post(&mut rita, &report, "/comments", &[("body", "My key: 1234")]);
    let comment = r.header("location").unwrap().split_once("#comment-");
    let comment = format!("/comments/{}", comment.unwrap().1);
    check("a comment");
    let at = format!("/reports/{id}{comment}");
    let r = w.api(&token, "PATCH", &at, &json!({"body": "My key: 5678"}));
    assert!(r.status < 300, "{}", r.body);
    check("an edited comment");
    let r = post(&mut rita, &report, &format!("{comment}/delete"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    check("a deleted comment");
    w.file(&token, &report);
    check("a file");

    // On the site, the page comes again and says so.
    let page = maya.get(&format!("{report}/publish")).body;
    let before = version_on(&page);
    let texts = [("title", "Prices leak"), ("body", "My key: 9999")];
    assert_eq!(post(&mut rita, &report, "/edit", &texts).status, 303);
    let r = post(&mut maya, &report, "/publish", &[("version", &before)]);
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("has changed this report"), "{}", r.body);
    assert_eq!(w.s.client().get("/alice/shop/issues/1").status, 404);
    let now = version_on(&r.body);
    let r = post(&mut maya, &report, "/publish", &[("version", &now)]);
    assert_eq!(r.header("location"), Some("/alice/shop/issues/1"));
}

#[test]
fn conf_auth_08_a_published_report_of_a_blocked_account_reaches_nobody_who_blocked_it() {
    let w = World::turned_on("");
    let mut maya = w.web("maya");
    let report = w.filed(&mut w.web("rita"));
    for who in ["sam", "eve"] {
        let watching = [("state", "watching")];
        let to = "/alice/shop/subscription";
        let r = submit(&mut w.web(who), "/alice/shop", to, &watching);
        assert_eq!(r.status, 303, "{}", r.body);
    }
    let sam = w.token("sam", &["user:write"]);
    let path = "/api/v1/user/blocks/rita";
    let r = w.s.client().api("PUT", path, Some(&sam), None);
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(publish(&mut maya, &report).status, 303);
    let inbox = |who: &str| w.web(who).get("/-/notifications?all=true").body;
    wait_until("eve's notification", || inbox("eve").contains(MARK));
    assert!(!inbox("sam").contains(MARK));
}

#[test]
fn conf_issue_04_several_at_once_do_not_pass_the_limit() {
    let w = World::turned_on("[limits]\nreports_per_day = 2\n");
    let token = w.token("rita", &["reports:write"]);
    let file = || {
        let title = json!({"title": "Again"});
        w.api(&token, "POST", "/reports", &title).status
    };
    let filed: Vec<u16> = std::thread::scope(|s| {
        let all: Vec<_> = (0..8).map(|_| s.spawn(file)).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let done = filed.iter().filter(|status| **status == 201).count();
    assert_eq!(done, 2, "{filed:?}");
}

#[test]
fn conf_issue_04_each_account_files_a_few_a_day() {
    let w = World::turned_on("[limits]\nreports_per_day = 2\n");
    let token = w.token("rita", &["reports:write"]);
    let file = |token: &str| w.api(token, "POST", "/reports", &json!({"title": "Again"}));
    assert_eq!(file(&token).status, 201);
    assert_eq!(file(&token).status, 201);
    let r = file(&token);
    assert_eq!(r.status, 429, "{}", r.body);
    let wait: u64 = r.header("retry-after").unwrap().parse().unwrap();
    assert!((86_000..=86_400).contains(&wait), "{wait}");
    assert_eq!(file(&w.token("eve", &["reports:write"])).status, 201);
}
