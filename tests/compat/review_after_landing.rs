// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review after landing (REVIEW-23): what landed with less than the full
//! review is listed until a person other than those who answer for it has
//! looked at it, and never holds anything up.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::http::{Resp, create_token, submit};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::facts::write;
use crate::fork_merge_requests::{api, token};
use crate::tiers::{open, stack, writer};

const LANDINGS: &str = "/alice/demo/landings";

/// main asks for one approval, and for none where only the docs change.
/// alice opens the merge requests; bob can write too.
pub(crate) struct Demo {
    pub(crate) s: TestServer,
    pub(crate) git: GitClient,
    pub(crate) w: PathBuf,
    pub(crate) url: String,
    pub(crate) alice: String,
    pub(crate) bob: String,
    _dir: tempfile::TempDir,
}

impl Demo {
    pub(crate) fn start() -> Self {
        // Reminders are due every second.
        let often = "[maintenance]\nreview_reminder_interval = \"1s\"\n";
        let s = TestServer::start_full(&[DEMO], often);
        let alice = token(&s, "alice");
        let bob = writer(&s, &alice, "bob");
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path().join("w");
        std::fs::create_dir_all(&w).unwrap();
        let url = s.url(&DEMO);
        git.ok(&w, &["init", "-q", "-b", "main"]);
        write(&w, "README", b"demo\n");
        write(&w, ".slath/paths.toml", b"[docs]\npaths = [\"docs/**\"]\n");
        git.ok(&w, &["add", "-A"]);
        git.ok(&w, &["commit", "-q", "-m", "init"]);
        git.ok(&w, &["push", "-q", &url, "main"]);
        let rule = json!({"pattern": "main", "required_approvals": 1, "tiers": [
            {"name": "standard"},
            {"name": "docs", "only": ["docs"], "approvals": 0},
        ]});
        let r = api(&s, &alice, "POST", "/alice/demo/protections", Some(rule));
        assert_eq!(r.status, 200, "{}", r.body);
        Self {
            s,
            git,
            w,
            url,
            alice,
            bob,
            _dir: dir,
        }
    }

    pub(crate) fn get(&self, token: &str, path: &str) -> Value {
        let r = api(&self.s, token, "GET", path, None);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.json()
    }

    /// The path of a merge request with a commit per file.
    pub(crate) fn open(&self, branch: &str, files: &[(&str, &[u8])]) -> String {
        self.git.ok(&self.w, &["fetch", "-q", &self.url, "main"]);
        self.git
            .ok(&self.w, &["switch", "-q", "-C", "main", "FETCH_HEAD"]);
        stack(&self.git, Path::new(&self.w), &self.url, branch, files);
        open(&self.s, &self.alice, branch)
    }

    pub(crate) fn approve(&self, path: &str) {
        let verdict = Some(json!({"verdict": "approve"}));
        let r = api(
            &self.s,
            &self.bob,
            "POST",
            &format!("{path}/reviews"),
            verdict,
        );
        assert_eq!(r.status, 201, "{}", r.body);
    }

    pub(crate) fn merge(&self, path: &str, up_to: Option<&str>) {
        let head = &self.get(&self.alice, path)["head_oid"];
        let mut body = json!({"strategy": "merge-commit", "expected_head_oid": head});
        if let Some(change) = up_to {
            body["upto_change"] = json!(change);
        }
        let r = api(
            &self.s,
            &self.alice,
            "POST",
            &format!("{path}/merge"),
            Some(body),
        );
        assert_eq!(r.status, 200, "{}", r.body);
    }

    fn review(&self, token: &str, path: &str, landing: i32) -> Resp {
        let path = format!("{path}/landings/{landing}/review");
        api(&self.s, token, "POST", &path, None)
    }

    pub(crate) fn landings(&self, query: &str) -> Vec<Value> {
        let list = self.get(&self.alice, &format!("{LANDINGS}{query}"));
        list["items"].as_array().unwrap().clone()
    }
}

#[test]
fn conf_review_23_what_landed_with_less_than_the_full_review_is_listed() {
    let d = Demo::start();
    // What somebody approved had the full review, in whichever tier.
    let code = d.open("code", &[("src/main.rs", b"fn main() {}\n")]);
    d.approve(&code);
    d.merge(&code, None);
    let read = d.open("read", &[("docs/read.md", b"Read\n")]);
    d.approve(&read);
    d.merge(&read, None);
    assert_eq!(d.landings("?reviewed=false"), Vec::<Value>::new());

    // What nobody but its author has read hadn't.
    let docs = d.open("docs", &[("docs/guide.md", b"How to\n")]);
    d.merge(&docs, None);
    let listed = d.landings("?reviewed=false");
    assert_eq!(listed.len(), 1, "{listed:?}");
    let landing = &listed[0];
    assert!(docs.ends_with(&format!("/{}", landing["merge_request"])));
    assert_eq!(landing["number"], 1);
    assert_eq!(landing["reasons"], json!(["tier"]));
    assert_eq!(landing["tier"], "docs");
    assert_eq!(landing["review"], "none");
    assert_eq!(landing["landed_by"], "alice");
    assert_eq!(landing["target_branch"], "main");
    assert_eq!(landing["reviewed_at"], Value::Null);
    let repo = d.s.repo_path(&DEMO);
    let main = d.git.ok(&repo, &["rev-parse", "main", "main~1"]);
    let main: Vec<&str> = main.lines().collect();
    assert_eq!(landing["after_oid"], main[0]);
    assert_eq!(landing["before_oid"], main[1]);
    // It holds nothing up.
    let next = d.open("next", &[("docs/next.md", b"Next\n")]);
    d.merge(&next, None);
    assert_eq!(d.landings("?reviewed=false").len(), 2);
}

#[test]
fn conf_review_23_each_part_of_a_stack_is_listed() {
    let d = Demo::start();
    let files: [(&str, &[u8]); 2] = [("docs/one.md", b"One\n"), ("docs/two.md", b"Two\n")];
    let path = d.open("stack", &files);
    let changes = d.get(&d.alice, &format!("{path}/stack"));
    let first = &crate::change_identity::ids(&changes)[0];
    d.merge(&path, Some(first));
    crate::fork_merge_requests::eventually(&d.s, "the rest has no revision", || {
        d.get(&d.alice, &path)["revisions"] == 2
    });
    d.merge(&path, None);
    let listed = d.landings("");
    let of: Vec<_> = listed
        .iter()
        .map(|landing| (landing["number"].as_i64(), landing["revision"].as_i64()))
        .collect();
    assert_eq!(of, [(Some(1), Some(1)), (Some(2), Some(2))]);
    assert_eq!(listed[0]["after_oid"], listed[1]["before_oid"]);
}

#[test]
fn conf_review_23_another_person_reviews_what_landed() {
    let d = Demo::start();
    let files: [(&str, &[u8]); 2] = [("docs/one.md", b"One\n"), ("docs/two.md", b"Two\n")];
    let path = d.open("docs", &files);
    d.merge(&path, None);

    // Not the author, who is accountable for it too, no bot, and nobody who
    // couldn't have approved it.
    assert_eq!(d.review(&d.alice, &path, 1).status, 403);
    let (ok, out, err) = d.s.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "bob",
            "--name",
            "agent",
            "--token-scopes",
            "repo:write,mrs:write",
            "--repo",
            "alice/demo",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    let role = Some(json!({"role": "write"}));
    let r = api(
        &d.s,
        &d.alice,
        "PUT",
        "/alice/demo/collaborators/agent",
        role,
    );
    assert!(r.status < 300, "{}", r.body);
    let bot: Value = serde_json::from_str(&out).unwrap();
    let r = d.review(bot["token"].as_str().unwrap(), &path, 1);
    assert_eq!(r.status, 403, "{}", r.body);
    d.s.create_user("mallory", PASSWORD, false);
    let mut mallory = d.s.login("mallory", PASSWORD);
    let mallory = create_token(&mut mallory, "mallory", &["repo:read", "mrs:write"]);
    let seen = api(&d.s, &mallory, "GET", &path, None).status;
    let expected = if seen == 200 { 403 } else { 404 };
    assert_eq!(d.review(&mallory, &path, 1).status, expected);
    assert_eq!(api(&d.s, &mallory, "GET", LANDINGS, None).status, seen);
    assert_eq!(d.review(&d.bob, &path, 2).status, 404);
    assert_eq!(d.landings("?reviewed=true").len(), 0);

    // bob has viewed one of the two files.
    let mut bob = d.s.login("bob", PASSWORD);
    let page = format!("{path}/files");
    let form = [("path", "docs/one.md"), ("viewed", "true"), ("back", &page)];
    let r = submit(&mut bob, &page, &format!("{path}/viewed"), &form);
    assert_eq!(r.status, 303, "{}", r.body);
    let r = d.review(&d.bob, &path, 1);
    assert_eq!(r.status, 200, "{}", r.body);
    let done = r.json();
    assert_eq!(done["reviewed_by"], "bob");
    assert_eq!(done["files_total"], 2);
    assert_eq!(done["files_viewed"], 1);
    assert!(done["reviewed_at"].is_string());
    assert_eq!(d.landings("?reviewed=false").len(), 0);
    assert_eq!(d.landings("?reviewed=true"), [done]);
    // Once is enough.
    assert_eq!(d.review(&d.bob, &path, 1).status, 409);
}

#[test]
fn conf_review_23_a_landing_can_be_reverted() {
    let d = Demo::start();
    let revert = |token: &str, path: &str| {
        let path = format!("{path}/landings/1/revert");
        api(&d.s, token, "POST", &path, None)
    };
    let guide = d.open("guide", &[("docs/guide.md", b"How to\n")]);
    d.merge(&guide, None);
    let more = d.open("more", &[("docs/more.md", b"More\n")]);
    d.merge(&more, None);

    // Only for those who can push a branch.
    d.s.create_user("mallory", PASSWORD, false);
    let mut mallory = d.s.login("mallory", PASSWORD);
    let mallory = create_token(&mut mallory, "mallory", &["repo:write", "mrs:write"]);
    assert!([403, 404].contains(&revert(&mallory, &guide).status));

    // A merge request like any other: it changes nothing yet.
    let r = revert(&d.bob, &guide);
    assert_eq!(r.status, 201, "{}", r.body);
    let made = r.json();
    assert_eq!(made["title"], "Revert: guide");
    assert_eq!(made["author"], "bob");
    assert_eq!(made["state"], "open");
    let undo = format!("/alice/demo/merge-requests/{}", made["number"]);
    crate::fork_merge_requests::eventually(&d.s, "the revert has no revision", || {
        d.get(&d.bob, &undo)["revisions"] == 1
    });
    let diff = api(&d.s, &d.bob, "GET", &format!("{undo}/diff"), None).body;
    assert!(diff.contains("-How to"), "{diff}");
    assert_eq!(diff.matches("diff --git").count(), 1, "{diff}");
    // The next one gets a branch of its own.
    let branch = |path: &str| d.get(&d.bob, path)["source_branch"].clone();
    let number = guide.rsplit('/').next().unwrap();
    assert_eq!(branch(&undo), format!("revert-{number}"));
    let again = revert(&d.bob, &guide).json()["number"].clone();
    let again = format!("/alice/demo/merge-requests/{again}");
    assert_eq!(branch(&again), format!("revert-{number}-2"));

    // Once it's undone, nothing is left to undo.
    d.merge(&undo, None);
    let r = revert(&d.bob, &guide);
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("Nothing of it is left"), "{}", r.body);

    // Later changes to the same lines aren't undone with it.
    let edit = d.open("edit", &[("docs/more.md", b"Even more\n")]);
    d.merge(&edit, None);
    let r = revert(&d.bob, &more);
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["code"], "merge_conflicts");
    assert_eq!(r.json()["paths"], json!(["docs/more.md"]));
}

#[test]
fn conf_review_23_the_pages_lead_to_what_is_left_to_review() {
    let d = Demo::start();
    let path = d.open("docs", &[("docs/guide.md", b"How to\n")]);
    let list = "/alice/demo/merge-requests";
    let view = format!("{list}?view=after-landing");
    let mut bob = d.s.login("bob", PASSWORD);
    // Without anything to review, nothing offers it.
    assert!(!bob.get(list).body.contains("Review after landing"));
    d.merge(&path, None);

    assert!(bob.get(list).body.contains("Review after landing"));
    let how = "Landed without another person&#39;s review (tier docs)";
    let shown = bob.get(&view).body;
    assert!(shown.contains(how), "{shown}");
    // Whoever answers for it isn't asked.
    let mut alice = d.s.login("alice", PASSWORD);
    assert!(!alice.get(&path).body.contains("Mark as reviewed"));
    let shown = bob.get(&path).body;
    assert!(shown.contains(how), "{shown}");
    assert!(shown.contains("Mark as reviewed"), "{shown}");
    let number = path.rsplit('/').next().unwrap();
    let issue = format!("/alice/demo/issues/new?merge_request={number}");
    assert!(shown.contains(&issue), "{shown}");
    assert!(bob.get(&issue).body.contains(&format!("About !{number}:")));

    let action = |what: &str| format!("{path}/landings/1/{what}");
    let r = submit(&mut bob, &path, &action("revert"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let r = submit(&mut bob, &path, &action("review"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let shown = bob.get(&path).body;
    assert!(!shown.contains("Mark as reviewed"), "{shown}");
    let done = "reviewed this after it landed (0 of 1 files viewed)";
    assert!(shown.contains(done), "{shown}");
    let shown = bob.get(&view).body;
    let nothing = "Nothing that landed waits for a review.";
    assert!(shown.contains(nothing), "{shown}");
    // What had its full review doesn't wait either, though it's recorded.
    let path = d.open("code", &[("src/lib.rs", b"// Code\n")]);
    d.approve(&path);
    d.merge(&path, None);
    let shown = bob.get(&view).body;
    assert!(shown.contains(nothing), "{shown}");
}

#[test]
fn conf_review_23_a_reminder_comes_once() {
    let d = Demo::start();
    let heard = |who: &str| {
        d.s.db.query_one(&format!(
            "SELECT count(*)::text FROM notifications n JOIN users u ON u.id = n.user_id
             JOIN namespaces s ON s.id = u.namespace_id
             WHERE s.name = '{who}' AND n.reason = 'review_reminder' AND n.unread"
        ))
    };
    let path = d.open("docs", &[("docs/guide.md", b"How to\n")]);
    let ask = Some(json!({"reviewers": ["bob"]}));
    let r = api(&d.s, &d.alice, "PUT", &format!("{path}/reviewers"), ask);
    assert_eq!(r.status, 200, "{}", r.body);
    d.merge(&path, None);
    let age = |days: i32| {
        d.s.db.execute(&format!(
            "UPDATE mr_landings SET landed_at = now() - interval '{days} days'"
        ));
    };
    // Not before the last of the ages, which are 2 and 7 days.
    age(6);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!((heard("alice"), heard("bob")), ("0".into(), "0".into()));
    age(8);
    crate::fork_merge_requests::eventually(&d.s, "no reminder", || {
        heard("alice") == "1" && heard("bob") == "1"
    });
    d.s.db.execute("UPDATE notifications SET unread = false");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!((heard("alice"), heard("bob")), ("0".into(), "0".into()));
}
