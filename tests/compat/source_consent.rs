// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Consent to publish a less visible source (REVIEW-37): it lasts as long
//! as whoever gave it can push to the source. After that, what is pushed
//! there doesn't reach the target, not even as an object, until someone who
//! can push there agrees again. A source that becomes less visible later
//! needs consent, too.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::http::{Client, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::fork_merge_requests::{api, commit, eventually, fork, http_url, token};

const MR: &str = "/alice/demo/merge-requests/1";

/// alice's public demo; bob's organization acme with the fork acme/hidden;
/// carol, a member of acme who gets the right to push to it in each test.
struct World {
    s: TestServer,
    git: GitClient,
    dir: tempfile::TempDir,
    alice: String,
    bob: String,
    carol: String,
    /// bob, signed in.
    web: Client,
}

impl World {
    fn start(visibility: &str) -> Self {
        let s = TestServer::start();
        s.create_user("bob", PASSWORD, false);
        s.create_user("carol", PASSWORD, false);
        let (alice, bob, carol) = (token(&s, "alice"), token(&s, "bob"), token(&s, "carol"));
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path().join("alice");
        std::fs::create_dir_all(&w).unwrap();
        git.ok(&w, &["init", "-q", "-b", "main"]);
        commit(&git, &w, "README");
        git.ok(&w, &["push", "-q", &s.url(&DEMO), "main"]);
        let public = json!({"visibility": "public"});
        let r = api(&s, &alice, "PATCH", "/alice/demo", Some(public));
        assert!(r.status < 300, "{}", r.body);
        let mut web = s.login("bob", PASSWORD);
        form(
            &mut web,
            "/-/orgs/new",
            "/-/orgs",
            &[("name", "acme"), ("display_name", "")],
        );
        form(
            &mut web,
            "/acme/-/members",
            "/acme/-/members",
            &[("username", "carol"), ("role", "member")],
        );
        fork(
            &s,
            &bob,
            json!({"namespace": "acme", "name": "hidden", "visibility": visibility}),
            "/acme/hidden/fork",
        );
        Self {
            s,
            git,
            dir,
            alice,
            bob,
            carol,
            web,
        }
    }

    fn collaborator(&self, role: Option<&str>) {
        let path = "/acme/hidden/collaborators/carol";
        let r = match role {
            Some(role) => api(&self.s, &self.bob, "PUT", path, Some(json!({"role": role}))),
            None => api(&self.s, &self.bob, "DELETE", path, None),
        };
        assert!(r.status < 300, "{}", r.body);
    }

    /// A clone of acme/hidden as `who`, on the branch topic.
    fn clone(&self, who: &str, token: &str) -> PathBuf {
        let d = self.dir.path().join(who);
        let url = http_url(&self.s, token, "acme/hidden");
        self.git.ok(self.dir.path(), &["clone", "-q", &url, who]);
        self.git.ok(&d, &["config", "user.name", who]);
        self.git
            .ok(&d, &["config", "user.email", &format!("{who}@example.org")]);
        self.git.ok(&d, &["switch", "-q", "-c", "topic"]);
        d
    }

    /// carol pushes topic and opens the merge request, agreeing if asked.
    fn open(&self, publish: bool) -> String {
        let c = self.clone("carol", &self.carol);
        let oid = commit(&self.git, &c, "first.txt");
        self.git.ok(&c, &["push", "-q", "origin", "topic"]);
        let body = json!({"source_repo": "acme/hidden", "source_branch": "topic",
                          "title": "Topic", "publish_source": publish});
        let r = api(
            &self.s,
            &self.carol,
            "POST",
            "/alice/demo/merge-requests",
            Some(body),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.json()["source_waits"], Value::Null);
        oid
    }

    fn mr(&self, token: &str) -> Value {
        api(&self.s, token, "GET", MR, None).json()
    }

    /// Everything the pushes so far started is done.
    fn settled(&self) {
        eventually(&self.s, "jobs still wait", || {
            self.s.db.query_one(
                "SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running') \
                    AND kind IN ('ref.updated', 'mr.fetch', 'mr.sync')",
            ) == "0"
        });
    }

    /// Whether alice/demo has the commit, in a ref or not.
    fn target_has(&self, oid: &str) -> bool {
        has(&self.git, &self.s.repo_path(&DEMO), oid)
    }

    /// bob pushes a commit that must not leave the fork.
    fn hidden_commit(&self, file: &str) -> String {
        let b = self.dir.path().join("bob");
        if !b.exists() {
            self.clone("bob", &self.bob);
            self.git.ok(&b, &["reset", "-q", "--hard", "origin/topic"]);
        }
        let oid = commit(&self.git, &b, file);
        self.git.ok(&b, &["push", "-q", "origin", "topic"]);
        self.settled();
        oid
    }

    /// The merge request stands still at `head` for `why`, and nothing of
    /// `hidden` reached alice/demo.
    fn stands_still(&self, why: &str, head: &str, hidden: &str) {
        let m = self.mr(&self.alice);
        assert_eq!(m["source_waits"], why, "{m}");
        crate::fork_merge_requests::the_list_agrees(&self.s, &self.alice);
        assert_eq!(m["head_oid"], head);
        assert!(!self.target_has(hidden), "the commit was copied");
        let refs = self.git.ok(&self.s.repo_path(&DEMO), &["for-each-ref"]);
        assert!(!refs.contains(hidden), "{refs}");
        // Nobody hears of it.
        for table in [
            "mr_revisions",
            "notifications",
            "webhook_deliveries",
            "timeline_events",
        ] {
            let q = format!("SELECT count(*)::text FROM {table} t WHERE t::text LIKE '%{hidden}%'");
            assert_eq!(self.s.db.query_one(&q), "0", "{table}");
        }
        // Also not without signing in, on any page of the merge request.
        let mut anyone = self.s.client();
        let page = anyone.get(MR);
        assert_eq!(page.status, 200);
        assert!(
            page.body
                .contains("New commits in the source aren't taken over"),
            "{}",
            page.body
        );
        assert!(!page.body.contains("/publish-source\""));
        assert!(!page.body.contains(&hidden[..12]), "{}", page.body);
        assert_eq!(
            anyone.get(&format!("/alice/demo/commit/{hidden}")).status,
            404
        );
    }

    /// bob agrees through `how`; the merge request goes on at `head`.
    fn agree(&mut self, by_api: bool, head: &str) {
        let page = self.web.get(MR).body;
        assert!(page.contains("/publish-source\""), "{page}");
        if by_api {
            let r = api(
                &self.s,
                &self.bob,
                "PATCH",
                MR,
                Some(json!({"publish_source": true})),
            );
            assert_eq!(r.status, 200, "{}", r.body);
        } else {
            form(&mut self.web, MR, &format!("{MR}/publish-source"), &[]);
        }
        eventually(&self.s, "the merge request didn't go on", || {
            self.mr(&self.alice)["head_oid"] == head
        });
        let m = self.mr(&self.alice);
        assert_eq!(m["source_waits"], Value::Null, "{m}");
        let page = self.s.client().get(MR).body;
        assert!(
            page.contains("confirmed that new commits from the source"),
            "{page}"
        );
        // There's nothing to agree to now.
        let r = api(
            &self.s,
            &self.bob,
            "PATCH",
            MR,
            Some(json!({"publish_source": true})),
        );
        assert_eq!(r.status, 409, "{}", r.body);
    }
}

fn has(git: &GitClient, repo: &Path, oid: &str) -> bool {
    let mut cmd = git.cmd(repo);
    cmd.args(["cat-file", "-e", oid])
        .status()
        .unwrap()
        .success()
}

fn form(c: &mut Client, page: &str, action: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, action, fields);
    assert_eq!(r.status, 303, "{action}: {}", r.body);
}

#[test]
fn conf_review_37_a_removed_collaborators_consent_ends() {
    let mut w = World::start("private");
    w.collaborator(Some("write"));
    let first = w.open(true);
    // While she can push, it doesn't matter who does.
    let second = w.hidden_commit("second.txt");
    eventually(&w.s, "no second revision", || {
        w.mr(&w.alice)["head_oid"] == second.as_str()
    });
    assert_ne!(first, second);

    // Reading isn't enough, and neither is nothing.
    w.collaborator(Some("read"));
    let third = w.hidden_commit("third.txt");
    w.stands_still("access_ended", &second, &third);
    w.collaborator(None);
    let fourth = w.hidden_commit("fourth.txt");
    w.stands_still("access_ended", &second, &fourth);

    // Who can't push to the source can't agree: not carol, who opened it,
    // and not alice, whose repository it goes to.
    for t in [&w.carol, &w.alice] {
        let r = api(&w.s, t, "PATCH", MR, Some(json!({"publish_source": true})));
        assert_eq!(r.status, 403, "{}", r.body);
    }
    // It can still be closed and opened again, which takes nothing over.
    for state in ["closed", "open"] {
        let r = api(&w.s, &w.alice, "PATCH", MR, Some(json!({"state": state})));
        assert_eq!(r.status, 200, "{}", r.body);
    }
    w.settled();
    w.stands_still("access_ended", &second, &fourth);
    w.agree(false, &fourth);
}

#[test]
fn conf_review_37_consent_ends_with_a_team_an_organization_or_the_account() {
    let mut w = World::start("private");
    form(
        &mut w.web,
        "/acme/-/teams",
        "/acme/-/teams",
        &[("name", "devs"), ("description", "")],
    );
    let join = |web: &mut Client| {
        let action = "/acme/-/teams/devs/members";
        form(web, "/acme/-/teams/devs", action, &[("username", "carol")]);
    };
    join(&mut w.web);
    form(
        &mut w.web,
        "/acme/hidden/settings/access",
        "/acme/hidden/settings/access/teams",
        &[("team", "devs"), ("role", "write")],
    );
    let first = w.open(true);

    let leave = "/acme/-/teams/devs/members/carol/remove";
    form(&mut w.web, "/acme/-/teams/devs", leave, &[]);
    let hidden = w.hidden_commit("team.txt");
    w.stands_still("access_ended", &first, &hidden);

    // Back in the team, her consent counts again, from the next push on.
    join(&mut w.web);
    assert_eq!(w.mr(&w.alice)["source_waits"], Value::Null);
    let shown = w.hidden_commit("back.txt");
    eventually(&w.s, "her consent doesn't count", || {
        w.mr(&w.alice)["head_oid"] == shown.as_str()
    });

    let r = w.web.get("/acme/-/members");
    assert_eq!(r.status, 200);
    form(
        &mut w.web,
        "/acme/-/members",
        "/acme/-/members/carol/remove",
        &[],
    );
    let hidden = w.hidden_commit("organization.txt");
    w.stands_still("access_ended", &shown, &hidden);

    // A suspended account can't push.
    let r = submit(
        &mut w.web,
        "/acme/-/members",
        "/acme/-/members",
        &[("username", "carol"), ("role", "member")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    join(&mut w.web);
    let shown = w.hidden_commit("again.txt");
    eventually(&w.s, "her consent doesn't count", || {
        w.mr(&w.alice)["head_oid"] == shown.as_str()
    });
    w.s.db.execute(
        "UPDATE users SET state = 'suspended' WHERE namespace_id = \
           (SELECT id FROM namespaces WHERE name = 'carol')",
    );
    let hidden = w.hidden_commit("suspended.txt");
    w.stands_still("access_ended", &shown, &hidden);
    w.agree(true, &hidden);
}

#[test]
fn conf_review_37_a_source_made_private_later_needs_consent() {
    let mut w = World::start("public");
    w.collaborator(Some("write"));
    let first = w.open(false);
    let private = |visibility: &str| {
        let body = json!({"visibility": visibility});
        let r = api(&w.s, &w.bob, "PATCH", "/acme/hidden", Some(body));
        assert!(r.status < 300, "{}", r.body);
    };
    private("internal");
    let internal = w.hidden_commit("internal.txt");
    w.stands_still("less_visible", &first, &internal);
    // Agreeing to publish what every signed-in person can read isn't
    // agreeing to publish what only a few can.
    let r = api(
        &w.s,
        &w.carol,
        "PATCH",
        MR,
        Some(json!({"publish_source": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    eventually(&w.s, "it didn't go on", || {
        w.mr(&w.alice)["head_oid"] == internal.as_str()
    });
    private("private");
    let hidden = w.hidden_commit("private.txt");
    w.stands_still("less_visible", &internal, &hidden);
    w.agree(true, &hidden);
}

/// The same with jj on both sides.
#[test]
fn conf_review_37_with_jj() {
    use crate::jj::{Jj, jj_binaries};
    let Some((version, bin)) = jj_binaries().into_iter().next() else {
        return;
    };
    let mut w = World::start("private");
    w.collaborator(Some("write"));
    let jj = Jj::new(&version, &bin);
    let push = |who: &str, token: &str, file: &str| {
        let d = w.dir.path().join(format!("jj-{who}"));
        let url = http_url(&w.s, token, "acme/hidden");
        jj.ok(w.dir.path(), &["git", "clone", &url, d.to_str().unwrap()]);
        let below = if who == "carol" {
            "main"
        } else {
            "topic@origin"
        };
        jj.ok(&d, &["new", below, "-m", file]);
        std::fs::write(d.join(file), "jj\n").unwrap();
        if who == "carol" {
            jj.ok(&d, &["bookmark", "create", "topic", "-r", "@"]);
        } else {
            jj.ok(&d, &["bookmark", "track", "topic@origin"]);
            jj.ok(&d, &["bookmark", "set", "topic", "-r", "@"]);
        }
        jj.ok(&d, &["git", "push", "--bookmark", "topic"]);
        jj.show(&d, "topic", "commit_id").trim().to_owned()
    };
    let first = push("carol", &w.carol, "first.txt");
    let body = json!({"source_repo": "acme/hidden", "source_branch": "topic",
                      "title": "Topic", "publish_source": true});
    let r = api(
        &w.s,
        &w.carol,
        "POST",
        "/alice/demo/merge-requests",
        Some(body),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    w.collaborator(None);
    let hidden = push("bob", &w.bob, "hidden.txt");
    w.settled();
    w.stands_still("access_ended", &first, &hidden);
    w.agree(false, &hidden);
}
