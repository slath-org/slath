// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Suspending an account and hiding everything it has written.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, create_repo, create_token, multipart, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

/// In every text of eve's.
const MARK: &str = "zanzibar";
const NOTE: &str = "Hidden by an administrator";
const LIST: &str = "/-/admin/users";

/// alice's public repository, where eve has opened issue 1 and merge request
/// 3 from a fork, and has commented on alice's issue 2. rosa is an
/// administrator.
struct World {
    s: TestServer,
    git: GitClient,
    dir: tempfile::TempDir,
    alice: String,
    eve: String,
    /// The address of a file that eve added to her issue.
    file: String,
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs() < 30, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl World {
    fn start() -> Self {
        let s = TestServer::start_full(&[DEMO], "");
        s.create_user("eve", PASSWORD, false);
        s.create_user("rosa", PASSWORD, true);
        s.db.execute("UPDATE users SET email_verified = true");
        let token = |who: &str| {
            let scopes = ["repo:write", "issues:write", "mrs:write"];
            create_token(&mut s.login(who, PASSWORD), who, &scopes)
        };
        let (alice, eve) = (token("alice"), token("eve"));
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        let mut w = Self {
            s,
            git,
            dir,
            alice,
            eve,
            file: String::new(),
        };
        w.push(&w.s.url(&DEMO), "main", "One");
        w.done(&w.alice, "PATCH", "", json!({"visibility": "public"}));
        w.file = w.upload();
        let text = format!("Buy {MARK} [now]({})", w.file);
        let issue = json!({"title": format!("All about {MARK}"), "body": text});
        w.done(&w.eve, "POST", "/issues", issue);
        w.done(&w.alice, "POST", "/issues", json!({"title": "Slow start"}));
        let text = json!({"body": format!("Try {MARK} instead")});
        w.done(&w.eve, "POST", "/issues/2/comments", text);
        w.done(&w.eve, "POST", "/forks", json!({"namespace": "eve"}));
        wait_until("the fork", || {
            let r = w.api(&w.eve, "GET", "/api/repos/eve/demo/fork", Value::Null);
            r.status == 200 && r.json()["state"] == "done"
        });
        let fork = format!("http://git:{}@{}/eve/demo.git", w.eve, w.s.addr);
        w.push(&fork, "topic", MARK);
        let request = json!({"title": format!("Add {MARK}"), "description": MARK,
                             "source_repo": "eve/demo", "source_branch": "topic"});
        w.done(&w.eve, "POST", "/merge-requests", request);
        create_repo(&mut w.web("eve"), "eve", MARK, "public");
        w
    }

    fn push(&self, url: &str, branch: &str, message: &str) {
        let dir = self.dir.path();
        if !dir.join(".git").exists() {
            self.git.ok(dir, &["init", "-q", "-b", "main"]);
        }
        let commit = ["commit", "-q", "--allow-empty", "-m", message];
        self.git.ok(dir, &commit);
        let to = format!("HEAD:refs/heads/{branch}");
        self.git.ok(dir, &["push", "-q", url, &to]);
    }

    fn upload(&self) -> String {
        let (kind, body) = multipart(&[("file", Some("list.txt"), MARK.as_bytes())]);
        let auth = format!("Bearer {}", self.eve);
        let headers = [("authorization", auth.as_str())];
        let path = "/api/v1/repos/alice/demo/attachments";
        let mut c = self.s.client();
        let r = c.request("POST", path, &headers, Some((&kind, body)));
        assert_eq!(r.status, 201, "{}", r.body);
        let url = r.json()["url"].as_str().unwrap().to_owned();
        let at = url.find("/alice/demo").unwrap();
        url[at..].to_owned()
    }

    fn api(&self, token: &str, method: &str, path: &str, body: Value) -> Resp {
        let path = match path.strip_prefix("/api") {
            Some(path) => format!("/api/v1{path}"),
            None => format!("/api/v1/repos/alice/demo{path}"),
        };
        let body = (!body.is_null()).then_some(&body);
        self.s.client().api(method, &path, Some(token), body)
    }

    fn done(&self, token: &str, method: &str, path: &str, body: Value) -> Value {
        let r = self.api(token, method, path, body);
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        serde_json::from_str(&r.body).unwrap_or(Value::Null)
    }

    fn web(&self, who: &str) -> Client {
        self.s.login(who, PASSWORD)
    }

    /// What rosa does with an account in the list of accounts.
    fn act(&self, name: &str, op: &str) -> Resp {
        let form = format!("{LIST}/{name}/{op}");
        submit(&mut self.web("rosa"), LIST, &form, &[])
    }

    /// The numbers of the merge requests that a clone sees.
    fn refs(&self) -> String {
        let public = format!("http://{}/alice/demo.git", self.s.addr);
        self.git.ok(self.dir.path(), &["ls-remote", &public])
    }
}

/// Pages and API answers that show something of eve's.
const PLACES: [&str; 8] = [
    "/alice/demo/issues/1",
    "/alice/demo/issues/2",
    "/alice/demo/issues?state=all",
    "/alice/demo/merge-requests?state=all",
    "/api/v1/repos/alice/demo/issues?state=all",
    "/api/v1/repos/alice/demo/issues/2/comments",
    "/api/v1/repos/alice/demo/merge-requests?state=all",
    "/-/search?q=zanzibar&type=repos",
];

/// Those that are gone while they're hidden.
const GONE: [&str; 6] = [
    "/alice/demo/merge-requests/3",
    "/api/v1/repos/alice/demo/merge-requests/3",
    "/eve",
    "/eve/zanzibar",
    "/eve/demo",
    "/api/v1/repos/eve/demo",
];

#[test]
fn conf_auth_08_what_a_hidden_account_wrote_is_found_nowhere() {
    let w = World::start();
    let mut anyone = w.s.client();
    for path in PLACES {
        let r = anyone.get(path);
        assert!(r.status == 200 && r.body.contains(MARK), "{path}");
    }
    for path in GONE {
        assert_eq!(anyone.get(path).status, 200, "{path}");
    }
    assert_eq!(anyone.get(&w.file).status, 200);
    assert!(w.refs().contains("refs/merge-requests/3/"));
    // What others say about her merge request doesn't lead to it, either.
    let comment = json!({"body": "Is this a quokka?"});
    w.done(&w.alice, "POST", "/merge-requests/3/comments", comment);
    let found = |word: &str| {
        let path = format!("/api/search/merge-requests?q={word}");
        let items = w.done(&w.alice, "GET", &path, Value::Null)["items"].clone();
        items.as_array().unwrap().len()
    };
    assert_eq!((found(MARK), found("quokka")), (1, 1));

    let r = w.act("eve", "suspend-and-hide");
    assert_eq!(r.status, 303, "{}", r.body);
    for word in [MARK, "quokka", "administrator"] {
        assert_eq!(found(word), 0, "{word}");
    }
    let list = w.web("rosa").get(r.header("location").unwrap()).body;
    assert!(list.contains("what it wrote is hidden"), "{list}");
    let mut alice = w.web("alice");
    for path in PLACES {
        for c in [&mut anyone, &mut alice] {
            let r = c.get(path);
            assert_eq!(r.status, 200, "{path}");
            // The search page repeats what was searched for.
            let is_gone = match path.starts_with("/-/search") {
                true => r.body.contains("No results for"),
                false => !r.body.contains(MARK),
            };
            assert!(is_gone, "{path}: {}", r.body);
        }
    }
    for path in GONE.iter().copied().chain([w.file.as_str()]) {
        for c in [&mut anyone, &mut alice] {
            assert_eq!(c.get(path).status, 404, "{path}");
        }
    }
    assert!(!w.refs().contains("refs/merge-requests/"));
    let issue = w.done(&w.alice, "GET", "/issues/1", Value::Null);
    assert_eq!(issue["title"], NOTE);
    assert_eq!(issue["body"], NOTE);
    assert_eq!(issue["state"], "closed");
    // Nothing that alice wrote is gone.
    assert!(anyone.get("/alice/demo/issues/2").body.contains(NOTE));
    assert!(anyone.get("/alice/demo").status == 200);

    // eve comes back, and with her what she wrote, except that it's closed.
    assert_eq!(w.act("eve", "unsuspend").status, 303);
    for path in PLACES {
        assert!(anyone.get(path).body.contains(MARK), "{path}");
    }
    for path in GONE.iter().copied().chain([w.file.as_str()]) {
        assert_eq!(anyone.get(path).status, 200, "{path}");
    }
    assert!(w.refs().contains("refs/merge-requests/3/"));
    let request = w.done(&w.alice, "GET", "/merge-requests/3", Value::Null);
    assert_eq!(request["state"], "closed");
    assert_eq!(request["title"], format!("Add {MARK}"));
    assert!(!anyone.get("/alice/demo/issues/1").body.contains(NOTE));
    let left = "SELECT count(*)::text FROM hidden_content";
    assert_eq!(w.s.db.query_one(left), "0");
}

#[test]
fn conf_auth_08_suspending_and_hiding_are_two_choices() {
    let w = World::start();
    let mut anyone = w.s.client();
    let issue = "/alice/demo/issues/1";
    // Only administrators do it, and not with somebody who is active, or
    // with themselves.
    let form = format!("{LIST}/eve/suspend-and-hide");
    let r = submit(&mut w.web("alice"), "/-/settings/profile", &form, &[]);
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(anyone.get(issue).body.contains(MARK));
    assert!(w.act("rosa", "suspend-and-hide").status >= 400);

    // Suspended alone, everything stays; later it's hidden after all.
    assert_eq!(w.act("eve", "suspend").status, 303);
    assert!(anyone.get(issue).body.contains(MARK));
    assert_eq!(anyone.get("/alice/demo/merge-requests/3").status, 200);
    assert_eq!(w.act("eve", "suspend-and-hide").status, 303);
    assert!(!anyone.get(issue).body.contains(MARK));
    // Twice is as good as once: the note itself isn't kept as the text.
    assert_eq!(w.act("eve", "suspend-and-hide").status, 303);

    // And it can be shown again while the account stays suspended.
    assert_eq!(w.act("eve", "show").status, 303);
    assert!(anyone.get(issue).body.contains(MARK));
    assert_eq!(anyone.get("/eve").status, 200);
    assert_eq!(w.api(&w.eve, "GET", "/issues/1", Value::Null).status, 401);
    let audit = "SELECT string_agg(action, ' ' ORDER BY created_at) FROM audit_events
                 WHERE action IN ('admin.user.hide', 'admin.user.show')";
    let done = "admin.user.hide admin.user.hide admin.user.show";
    assert_eq!(w.s.db.query_one(audit), done);
}

#[test]
fn conf_auth_08_hidden_texts_are_deleted_with_the_account() {
    let w = World::start();
    w.s.create_user("ada", PASSWORD, false);
    w.s.db.execute("UPDATE users SET email_verified = true");
    let ada = create_token(&mut w.web("ada"), "ada", &["repo:read", "issues:write"]);
    let text = json!({"body": MARK});
    w.done(&ada, "POST", "/issues/2/comments", text);
    assert_eq!(w.act("ada", "suspend-and-hide").status, 303);
    let kept = "SELECT count(*)::text FROM hidden_content WHERE content->>'text' = 'zanzibar'";
    assert_eq!(w.s.db.query_one(kept), "1");
    let args = ["admin", "delete-user", "--username", "ada"];
    let (ok, out, err) = w.s.slath(&args, None);
    assert!(ok, "{out}{err}");
    assert_eq!(w.s.db.query_one(kept), "0");
    let comments = w.done(&w.alice, "GET", "/issues/2/comments", Value::Null);
    assert!(comments.to_string().contains(NOTE), "{comments}");
}

#[test]
fn conf_auth_08_the_approval_of_a_hidden_account_counts_no_longer() {
    let w = World::start();
    let writer = json!({"role": "write"});
    w.done(&w.alice, "PUT", "/collaborators/eve", writer);
    w.push(&w.s.url(&DEMO), "fix", "Fix it");
    let request = json!({"title": "Fix it", "source_branch": "fix"});
    let made = w.done(&w.alice, "POST", "/merge-requests", request);
    let at = format!("/merge-requests/{}/reviews", made["number"]);
    let approval = json!({"verdict": "approve", "body": MARK});
    w.done(&w.eve, "POST", &at, approval);
    let review = || w.done(&w.alice, "GET", &at, Value::Null).to_string();
    assert!(review().contains("approve") && review().contains(MARK));

    assert_eq!(w.act("eve", "suspend-and-hide").status, 303);
    let hidden = review();
    assert!(hidden.contains(NOTE), "{hidden}");
    for gone in ["approve", MARK] {
        assert!(!hidden.contains(gone), "{hidden}");
    }
    assert_eq!(w.act("eve", "show").status, 303);
    assert!(review().contains("approve") && review().contains(MARK));
}

#[test]
fn conf_auth_08_showing_an_account_makes_no_repository_public_that_others_keep_private() {
    let w = World::start();
    let mut eve = w.web("eve");
    for name in ["kept", "moved"] {
        create_repo(&mut eve, "eve", name, "public");
    }
    let admin = json!({"role": "admin"});
    w.done(
        &w.eve,
        "PUT",
        "/api/repos/eve/kept/collaborators/alice",
        admin,
    );
    assert_eq!(w.act("eve", "suspend-and-hide").status, 303);
    let mut anyone = w.s.client();
    for name in ["kept", "moved", MARK] {
        assert_eq!(anyone.get(&format!("/eve/{name}")).status, 404, "{name}");
    }
    // Alice administers one of them and wants it to be private. Another is
    // hers by now.
    let private = json!({"visibility": "private"});
    w.done(&w.alice, "PATCH", "/api/repos/eve/kept", private);
    w.s.db.execute(
        "UPDATE repositories SET namespace_id = (SELECT id FROM namespaces WHERE name = 'alice')
         WHERE name = 'moved'",
    );
    assert_eq!(w.act("eve", "unsuspend").status, 303);
    assert_eq!(anyone.get("/eve/zanzibar").status, 200);
    assert_eq!(anyone.get("/eve/kept").status, 404);
    assert_eq!(anyone.get("/alice/moved").status, 404);
}

#[test]
fn conf_auth_08_private_reports_of_a_hidden_account_are_hidden_too() {
    let w = World::start();
    w.done(&w.alice, "PATCH", "", json!({"private_reports": true}));
    let token = |who: &str| create_token(&mut w.web(who), "reports", &["reports:write"]);
    let (alice, eve) = (token("alice"), token("eve"));
    let text = json!({"title": format!("Buy {MARK}"), "body": MARK});
    let made = w.done(&eve, "POST", "/reports", text);
    let at = format!("/reports/{}", made["id"].as_str().unwrap());
    let renamed = json!({"title": format!("Buy more {MARK}")});
    w.done(&eve, "PATCH", &at, renamed);
    let comments = format!("{at}/comments");
    w.done(&eve, "POST", &comments, json!({"body": MARK}));
    w.done(&alice, "POST", &comments, json!({"body": "No"}));
    let everything = |token: &str| {
        let whole = w.done(token, "GET", &at, Value::Null);
        let said = w.done(token, "GET", &comments, Value::Null);
        let page = w.web("alice").get(&format!("/alice/demo{at}")).body;
        (whole.clone(), format!("{whole}{said}{page}"))
    };
    let (before, all) = everything(&alice);
    assert!(all.contains(MARK), "{all}");

    assert_eq!(w.act("eve", "suspend-and-hide").status, 303);
    let (hidden, all) = everything(&alice);
    assert!(!all.contains(MARK) && all.contains(NOTE), "{all}");
    assert!(all.contains("No"), "{all}");
    // Whoever was about to publish it has to look again.
    assert!(
        hidden["version"].as_i64() > before["version"].as_i64(),
        "{hidden}"
    );

    assert_eq!(w.act("eve", "show").status, 303);
    let (shown, all) = everything(&alice);
    assert_eq!(shown["title"], before["title"]);
    assert_eq!(shown["body"], before["body"]);
    assert!(!all.contains(NOTE), "{all}");
}
