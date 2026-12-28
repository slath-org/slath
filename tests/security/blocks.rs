// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Blocked accounts: they only read in the repositories of whoever blocked
//! them, on every surface, and between two people nothing arrives.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, create_token, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};
use slath_tests::smtp::SmtpServer;
use slath_tests::sshd::{self, Sshd};

const WHY: &str = "The owner of this repository has blocked you.";

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs() < 30, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// alice's public repository with one commit, where bob writes; eve is a
/// stranger.
struct World {
    s: TestServer,
    git: GitClient,
    dir: tempfile::TempDir,
    alice: String,
    bob: String,
    eve: String,
}

impl World {
    fn start(config: &str) -> Self {
        let s = TestServer::start_full(&[DEMO], config);
        for name in ["bob", "eve"] {
            s.create_user(name, PASSWORD, false);
        }
        s.db.execute("UPDATE users SET email_verified = true");
        let token = |who: &str| {
            let scopes = ["repo:write", "issues:write", "mrs:write", "user:write"];
            create_token(&mut s.login(who, PASSWORD), who, &scopes)
        };
        let (alice, bob, eve) = (token("alice"), token("bob"), token("eve"));
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        git.ok(dir.path(), &["init", "-q", "-b", "main"]);
        git.ok(dir.path(), &["commit", "-q", "--allow-empty", "-m", "One"]);
        git.ok(dir.path(), &["push", "-q", &s.url(&DEMO), "main"]);
        let w = Self {
            s,
            git,
            dir,
            alice,
            bob,
            eve,
        };
        w.done(&w.alice, "PATCH", "", json!({"visibility": "public"}));
        let writer = json!({"role": "write"});
        w.done(&w.alice, "PUT", "/collaborators/bob", writer);
        w
    }

    /// A request about a repository of alice's, or elsewhere in the API.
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

    fn block(&self, name: &str) {
        let path = format!("/api/user/blocks/{name}");
        self.done(&self.alice, "PUT", &path, json!({"note": "Rude in #1"}));
    }

    fn unblock(&self, name: &str) {
        let path = format!("/api/user/blocks/{name}");
        self.done(&self.alice, "DELETE", &path, Value::Null);
    }

    fn url(&self, token: &str, repo: &str) -> String {
        format!("http://git:{token}@{}/{repo}.git", self.s.addr)
    }

    /// Pushes a new commit, and says what Git printed if that failed.
    fn push(&self, url: &str, branch: &str, ssh: Option<&str>) -> Result<(), String> {
        let dir = self.dir.path();
        let commit = ["commit", "-q", "--allow-empty", "-m", branch];
        self.git.ok(dir, &commit);
        let mut cmd = self.git.cmd(dir);
        cmd.args(["push", "-q", url, &format!("HEAD:refs/heads/{branch}")]);
        if let Some(ssh) = ssh {
            cmd.env("GIT_SSH_COMMAND", ssh);
        }
        let out = cmd.output().unwrap();
        match out.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
        }
    }

    /// bob's bot, which writes in alice's repository, too: its token.
    fn bot(&self) -> String {
        let new = json!({"username": "bob-bot"});
        self.done(&self.bob, "POST", "/api/user/bots", new);
        let writer = json!({"role": "write"});
        self.done(&self.alice, "PUT", "/collaborators/bob-bot", writer);
        let mut bob = self.s.login("bob", PASSWORD);
        let fields = [
            ("name", "job"),
            ("repos", "alice/demo"),
            ("scopes", "repo:write"),
            ("scopes", "issues:write"),
            ("expires", "30"),
        ];
        let page = "/-/bots/bob-bot";
        let r = submit(&mut bob, page, &format!("{page}/tokens"), &fields);
        let at = r
            .body
            .find("slath_")
            .unwrap_or_else(|| panic!("{}", r.body));
        let is_part = |c: &char| c.is_ascii_alphanumeric() || *c == '_';
        r.body[at..].chars().take_while(is_part).collect()
    }

    /// Fails unless the API refuses it because of the block.
    fn refused(&self, token: &str, method: &str, path: &str, body: Value) {
        let r = self.api(token, method, path, body);
        assert_eq!(r.status, 403, "{method} {path}: {}", r.body);
        assert_eq!(r.json()["code"], "blocked", "{method} {path}: {}", r.body);
        assert!(r.body.contains(WHY), "{}", r.body);
    }

    fn inbox(&self, token: &str) -> usize {
        let all = self.done(token, "GET", "/api/notifications?all=true", Value::Null);
        all["items"].as_array().unwrap().len()
    }
}

/// A key of `who`, and the command that uses it.
fn ssh_of(w: &World, sshd: &Sshd, who: &str) -> (PathBuf, String) {
    let (key, public) = sshd::keygen(w.dir.path(), who);
    w.s.add_ssh_key(who, &public);
    let command = sshd.git_ssh_command(&key);
    (key, command)
}

#[test]
fn conf_auth_08_a_blocked_account_only_reads_on_every_surface() {
    let w = World::start("");
    let sshd = (!sshd::skipped()).then(|| Sshd::start(&w.s));
    let ssh = sshd.as_ref().map(|sshd| ssh_of(&w, sshd, "bob").1);
    let bot = w.bot();
    let issue = json!({"title": "It's loud"});
    w.done(&w.bob, "POST", "/issues", issue.clone());
    w.done(&bot, "POST", "/issues", issue.clone());
    let http = w.url(&w.bob, "alice/demo");
    w.push(&http, "topic", None).unwrap();
    let mr = json!({"title": "Quieter", "source_branch": "topic"});
    w.done(&w.bob, "POST", "/merge-requests", mr);

    w.block("bob");
    let comment = json!({"body": "Hello?"});
    let writes = [
        ("POST", "/issues", issue.clone()),
        ("PATCH", "/issues/1", json!({"state": "closed"})),
        ("POST", "/issues/1/comments", comment.clone()),
        ("PATCH", "/issues/1", json!({"labels": ["bug"]})),
        ("POST", "/merge-requests/3/comments", comment.clone()),
        ("PATCH", "/merge-requests/3", json!({"title": "Louder"})),
        ("POST", "/merge-requests/3/merge", json!({})),
        ("POST", "/forks", json!({"namespace": "bob"})),
    ];
    for (method, path, body) in writes {
        w.refused(&w.bob, method, path, body);
    }
    // Their bot is blocked with them.
    w.refused(&bot, "POST", "/issues", issue.clone());
    let e = w.push(&w.url(&bot, "alice/demo"), "bot", None).unwrap_err();
    assert!(e.contains("403"), "{e}");

    let e = w.push(&http, "more", None).unwrap_err();
    assert!(e.contains("403"), "{e}");
    if let (Some(sshd), Some(ssh)) = (&sshd, &ssh) {
        let e = w.push(&sshd.url("alice", "demo"), "more", Some(ssh));
        let e = e.unwrap_err();
        assert!(e.contains("has blocked you"), "{e}");
        let ls = ["ls-remote", &sshd.url("alice", "demo")];
        let mut cmd = w.git.cmd(w.dir.path());
        cmd.args(ls).env("GIT_SSH_COMMAND", ssh);
        assert!(cmd.output().unwrap().status.success());
    }
    let mut web = w.s.login("bob", PASSWORD);
    let r = web.get("/alice/demo/issues/1");
    assert_eq!(r.status, 200);
    let token = slath_tests::http::csrf_token(&r.body).unwrap();
    let fields = [("_csrf", token.as_str()), ("title", "It's loud")];
    let r = web.post_form("/alice/demo/issues", &fields);
    assert_eq!(r.status, 403);
    assert!(r.body.contains(WHY), "{}", r.body);

    // They still read.
    for path in ["", "/issues/1", "/merge-requests/3"] {
        assert_eq!(
            w.api(&w.bob, "GET", path, Value::Null).status,
            200,
            "{path}"
        );
    }
    w.git.ok(w.dir.path(), &["ls-remote", &http]);
    // Elsewhere nothing changes for them.
    w.done(&w.bob, "GET", "/api/user", Value::Null);

    // The role is still there afterwards.
    w.unblock("bob");
    w.done(&w.bob, "POST", "/issues/1/comments", comment);
    w.done(&bot, "POST", "/issues", issue);
    w.push(&http, "more", None).unwrap();
}

#[test]
fn conf_auth_08_an_open_merge_request_takes_nothing_new() {
    let w = World::start("");
    let fork = json!({"namespace": "eve"});
    w.done(&w.eve, "POST", "/forks", fork);
    wait_until("the fork", || {
        let r = w.api(&w.eve, "GET", "/api/repos/eve/demo/fork", Value::Null);
        r.status == 200 && r.json()["state"] == "done"
    });
    let url = w.url(&w.eve, "eve/demo");
    w.push(&url, "topic", None).unwrap();
    let mr = json!({"title": "A", "source_repo": "eve/demo", "source_branch": "topic"});
    w.done(&w.eve, "POST", "/merge-requests", mr);
    let head = || {
        let r = w.done(&w.alice, "GET", "/merge-requests/1", Value::Null);
        r["head_oid"].as_str().unwrap().to_owned()
    };
    let before = head();

    w.block("eve");
    // It's their fork, so they can push there.
    w.push(&url, "topic", None).unwrap();
    let pushed = w.git.ok(w.dir.path(), &["rev-parse", "HEAD"]);
    wait_until("the job after the push", || {
        w.s.db
            .query_one("SELECT count(*)::text FROM jobs WHERE state = 'running' OR (state = 'ready' AND run_at <= now())")
            == "0"
    });
    assert_eq!(head(), before);
    let mut web = w.s.login("alice", PASSWORD);
    let page = web.get("/alice/demo/merge-requests/1").body;
    assert!(!page.contains(&pushed.trim()[..10]), "{page}");

    // alice closes it, and eve can't open it again.
    let closed = json!({"state": "closed"});
    w.done(&w.alice, "PATCH", "/merge-requests/1", closed);
    let open = json!({"state": "open"});
    w.refused(&w.eve, "PATCH", "/merge-requests/1", open);

    w.unblock("eve");
    w.done(
        &w.eve,
        "PATCH",
        "/merge-requests/1",
        json!({"state": "open"}),
    );
    wait_until("the new commit", || head() == pushed.trim());
}

#[test]
fn conf_auth_08_a_second_account_does_not_push_for_a_blocked_one() {
    let w = World::start("");
    w.s.create_user("eva", PASSWORD, false);
    w.s.db.execute("UPDATE users SET email_verified = true");
    let eva = create_token(&mut w.s.login("eva", PASSWORD), "eva", &["repo:write"]);
    w.done(&w.eve, "POST", "/forks", json!({"namespace": "eve"}));
    wait_until("the fork", || {
        let r = w.api(&w.eve, "GET", "/api/repos/eve/demo/fork", Value::Null);
        r.status == 200 && r.json()["state"] == "done"
    });
    for name in ["eva", "bob"] {
        let path = format!("/api/repos/eve/demo/collaborators/{name}");
        w.done(&w.eve, "PUT", &path, json!({"role": "write"}));
    }
    w.push(&w.url(&w.eve, "eve/demo"), "topic", None).unwrap();
    let mr = json!({"title": "A", "source_repo": "eve/demo", "source_branch": "topic"});
    w.done(&w.eve, "POST", "/merge-requests", mr);
    let head = || {
        let r = w.done(&w.alice, "GET", "/merge-requests/1", Value::Null);
        r["head_oid"].as_str().unwrap().to_owned()
    };
    let before = head();
    w.block("eve");
    // Eva isn't blocked, but this merge request is eve's.
    w.push(&w.url(&eva, "eve/demo"), "topic", None).unwrap();
    wait_until("the job after the push", || {
        w.s.db
            .query_one("SELECT count(*)::text FROM jobs WHERE state = 'running' OR (state = 'ready' AND run_at <= now())")
            == "0"
    });
    assert_eq!(head(), before);
    // Bob writes in alice's repository, so he can finish it.
    w.push(&w.url(&w.bob, "eve/demo"), "topic", None).unwrap();
    let pushed = w.git.ok(w.dir.path(), &["rev-parse", "HEAD"]);
    wait_until("bob's commit", || head() == pushed.trim());
}

#[test]
fn conf_auth_08_nothing_arrives_from_somebody_one_has_blocked() {
    let smtp = SmtpServer::start();
    let w = World::start(&smtp.config());
    // eve's repository, where alice and bob both write.
    let mut eve = w.s.login("eve", PASSWORD);
    slath_tests::http::create_repo(&mut eve, "eve", "club", "private");
    for name in ["alice", "bob"] {
        let path = format!("/api/repos/eve/club/collaborators/{name}");
        w.done(&w.eve, "PUT", &path, json!({"role": "write"}));
    }
    let club = |token: &str, method: &str, path: &str, body: Value| {
        w.api(token, method, &format!("/api/repos/eve/club{path}"), body)
    };
    w.block("bob");

    // bob isn't blocked in eve's repository, but alice hears nothing.
    let text = json!({"title": "Party", "body": "@alice @eve, are you coming?"});
    assert_eq!(club(&w.bob, "POST", "/issues", text).status, 201);
    let assigned = json!({"assignees": ["alice"]});
    let r = club(&w.bob, "PATCH", "/issues/1", assigned.clone());
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["errors"][0]["code"], "blocked", "{}", r.body);
    wait_until("eve's notification", || w.inbox(&w.eve) == 1);
    let mail = smtp.wait_for_text("are you coming?", Duration::from_secs(20));
    assert!(mail.to.iter().any(|to| to.contains("eve")), "{mail:?}");
    assert_eq!(w.inbox(&w.alice), 0);
    let to_alice = |m: &slath_tests::smtp::Received| {
        m.to.iter().any(|to| to.contains("alice")) && m.data.contains("are you coming?")
    };
    assert!(!smtp.messages().iter().any(to_alice));

    // From others everything arrives, about bob's issue, too.
    let r = club(&w.eve, "PATCH", "/issues/1", assigned);
    assert_eq!(r.status, 200, "{}", r.body);
    wait_until("alice's notification", || w.inbox(&w.alice) == 1);
}

#[test]
fn conf_auth_08_only_owners_know_and_change_whom_an_organization_blocks() {
    let w = World::start("");
    w.done(&w.alice, "POST", "/api/orgs", json!({"name": "acme"}));
    let member = json!({"role": "member"});
    w.done(&w.alice, "PUT", "/api/orgs/acme/members/bob", member);
    let mut alice = w.s.login("alice", PASSWORD);
    slath_tests::http::create_repo(&mut alice, "acme", "tool", "internal");

    let blocks = "/api/orgs/acme/blocks";
    let eve = "/api/orgs/acme/blocks/eve";
    for token in [&w.bob, &w.eve] {
        assert_eq!(w.api(token, "GET", blocks, Value::Null).status, 404);
        assert_eq!(w.api(token, "PUT", eve, Value::Null).status, 404);
        assert_eq!(w.api(token, "DELETE", eve, Value::Null).status, 404);
    }
    let mut bob: Client = w.s.login("bob", PASSWORD);
    assert_eq!(bob.get("/acme/-/blocked").status, 404);

    let r = w.api(&w.alice, "PUT", eve, json!({"note": "Spam"}));
    assert_eq!(r.status, 204, "{}", r.body);
    let all = w.done(&w.alice, "GET", blocks, Value::Null);
    let first = &all["items"][0];
    assert_eq!(first["username"], "eve");
    assert_eq!(first["note"], "Spam");
    assert_eq!(first["blocked_by"], "alice");
    let issue = json!({"title": "Hi"});
    let r = w.api(&w.eve, "POST", "/api/repos/acme/tool/issues", issue.clone());
    assert_eq!(r.json()["code"], "blocked", "{}", r.body);

    // A blocked member can't make repositories there, and an owner can't be
    // blocked. Whoever becomes one isn't any more.
    w.done(&w.alice, "PUT", "/api/orgs/acme/blocks/bob", Value::Null);
    let repo = json!({"name": "mine", "namespace": "acme", "visibility": "private"});
    let r = w.api(&w.bob, "POST", "/api/repos", repo.clone());
    assert!(r.status == 403 || r.status == 422, "{}", r.body);
    let owner = json!({"role": "owner"});
    w.done(&w.alice, "PUT", "/api/orgs/acme/members/bob", owner);
    w.done(&w.bob, "POST", "/api/repos", repo);
    for name in ["bob", "alice", "nobody-here"] {
        let path = format!("/api/orgs/acme/blocks/{name}");
        let r = w.api(&w.alice, "PUT", &path, Value::Null);
        assert_eq!(r.status, 422, "{name}: {}", r.body);
    }

    let audit = "SELECT string_agg(action || ' ' || (data->>'username'), ', ' ORDER BY id)
                 FROM audit_events WHERE action LIKE 'block.%'";
    assert_eq!(w.s.db.query_one(audit), "block.add eve, block.add bob");
}

#[test]
fn conf_auth_08_blocking_on_the_pages() {
    let w = World::start("");
    let mut alice = w.s.login("alice", PASSWORD);
    let mut bob = w.s.login("bob", PASSWORD);
    let profile = alice.get("/bob").body;
    let link = "/-/settings/blocked?name=bob";
    assert!(profile.contains(link), "{profile}");
    // Not for oneself, and not for visitors.
    assert!(!bob.get("/bob").body.contains(link));
    assert!(!w.s.client().get("/bob").body.contains(link));

    let page = "/-/settings/blocked";
    assert!(alice.get(link).body.contains("value=\"bob\""));
    let r = submit(&mut alice, page, page, &[("username", "alice")]);
    assert_eq!(r.status, 422);
    assert!(
        r.body.contains("You can&#39;t block yourself."),
        "{}",
        r.body
    );
    let fields = [("username", "bob"), ("note", "Rude")];
    assert_eq!(submit(&mut alice, page, page, &fields).status, 303);
    assert!(alice.get(page).body.contains("Rude"));
    assert!(
        alice
            .get("/bob")
            .body
            .contains("You have blocked this account.")
    );
    // Nobody else learns of it, except by being stopped.
    for body in [
        bob.get("/alice").body,
        bob.get("/bob").body,
        bob.get("/alice/demo").body,
    ] {
        // The menu of an account leads to one's own list.
        let said = body.replace("/-/settings/blocked", "");
        assert!(
            !said.contains("Rude") && !said.contains("blocked"),
            "{body}"
        );
    }
    let remove = format!("{page}/remove");
    let r = submit(&mut alice, page, &remove, &[("username", "bob")]);
    assert_eq!(r.status, 303);
    assert!(alice.get(page).body.contains("Nobody is blocked."));
    w.done(&w.bob, "POST", "/issues", json!({"title": "Back"}));
}
