// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Landing by push: a merge request whose commits reach its target branch
//! by `git push` or `jj git push` of that branch is merged by the pusher,
//! with no step in Slath. Merge requests whose commits didn't land stay
//! open.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::jj::{Jj, jj_binaries};

/// alice, her token, and her repository, as Git sees it.
pub(crate) struct Ctx {
    pub s: TestServer,
    pub token: String,
    pub url: String,
    pub git: GitClient,
}

impl Ctx {
    pub fn start() -> Self {
        let s = TestServer::start();
        let mut alice = s.login("alice", PASSWORD);
        let token = slath_tests::http::create_token(&mut alice, "l", &["repo:write", "mrs:write"]);
        Self {
            url: s.url(&DEMO),
            s,
            token,
            git: GitClient::new(),
        }
    }

    pub fn api(&self, method: &str, path: &str, body: Option<Value>) -> slath_tests::http::Resp {
        self.s.client().api(
            method,
            &format!("/api/v1/repos/alice/demo{path}"),
            Some(&self.token),
            body.as_ref(),
        )
    }

    pub fn open_mr(&self, branch: &str) -> i64 {
        let r = self.api(
            "POST",
            "/merge-requests",
            Some(json!({"source_branch": branch, "title": format!("Merge {branch}")})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["number"].as_i64().unwrap()
    }

    pub fn mr(&self, n: i64) -> Value {
        self.api("GET", &format!("/merge-requests/{n}"), None)
            .json()
    }

    /// Waits until merge request `n` is in `state`.
    pub fn wait_state(&self, n: i64, state: &str) -> Value {
        let start = Instant::now();
        loop {
            let m = self.mr(n);
            if m["state"] == state {
                return m;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "!{n} is {}, not {state}\n{}",
                m["state"],
                self.s.log()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn page(&self, n: i64) -> String {
        let mut alice = self.s.login("alice", PASSWORD);
        let r = alice.get(&format!("/alice/demo/merge-requests/{n}"));
        assert_eq!(r.status, 200);
        r.body
    }

    pub fn push(&self, w: &Path, refspecs: &[&str]) {
        let mut args = vec!["push", "-q", self.url.as_str()];
        args.extend_from_slice(refspecs);
        self.git.ok(w, &args);
    }
}

pub(crate) fn seed(c: &Ctx, w: &Path) {
    std::fs::create_dir_all(w).unwrap();
    c.git.ok(w, &["init", "-q", "-b", "main"]);
    commit(c, w, "README", "demo\n", "init");
    c.push(w, &["main"]);
}

pub(crate) fn commit(c: &Ctx, w: &Path, file: &str, text: &str, msg: &str) {
    std::fs::write(w.join(file), text).unwrap();
    c.git.ok(w, &["add", "-A"]);
    c.git.ok(w, &["commit", "-q", "-m", msg]);
}

#[test]
fn conf_review_07_git_push_of_the_target_merges() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);

    // Two topics; only the first reaches main.
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    commit(&c, &w, "b.txt", "b\n", "Add b");
    c.push(&w, &["topic"]);
    let landed = c.open_mr("topic");
    c.git.ok(&w, &["switch", "-q", "-c", "other", "main"]);
    commit(&c, &w, "o.txt", "o\n", "Other");
    c.push(&w, &["other"]);
    let other = c.open_mr("other");

    // Fast-forward main locally and push it.
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(&w, &["merge", "-q", "--ff-only", "topic"]);
    c.push(&w, &["main"]);
    let m = c.wait_state(landed, "merged");
    assert!(m["merged_at"].is_string(), "{m}");
    assert!(
        c.page(landed).contains("merged this by pushing to main"),
        "the timeline names the push"
    );
    // The unrelated merge request stays open; so does it after more pushes.
    commit(&c, &w, "c.txt", "c\n", "More on main");
    c.push(&w, &["main"]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(c.mr(other)["state"], "open");
}

#[test]
fn conf_review_07_merge_commit_pushed_with_the_source_deleted() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    // main moved meanwhile, so a fast-forward isn't possible.
    c.git.ok(&w, &["switch", "-q", "main"]);
    commit(&c, &w, "m.txt", "m\n", "Main moves");
    c.push(&w, &["main"]);

    // The source gains a commit, then everything lands in one push that
    // also deletes the branch: merged with that last commit, not closed.
    c.git.ok(&w, &["switch", "-q", "topic"]);
    commit(&c, &w, "b.txt", "b\n", "Add b");
    let head = c.git.ok(&w, &["rev-parse", "HEAD"]).trim().to_owned();
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(
        &w,
        &["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"],
    );
    c.push(&w, &["topic", "main"]);
    c.push(&w, &[":topic"]);
    let m = c.wait_state(n, "merged");
    assert_eq!(m["head_oid"], head.as_str(), "{m}");
    assert_eq!(m["revisions"], 2, "{m}");
}

#[test]
fn conf_review_07_the_source_is_deleted_before_its_landing_is_handled() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    let is_idle = "SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running')
                    AND kind = 'ref.updated'";
    let start = Instant::now();
    while c.s.db.query_one(is_idle) != "0" {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(50));
    }
    // The job of the next push starts late, as if the server was busy, but
    // the one after it doesn't.
    c.s.db.execute(
        "CREATE FUNCTION late() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
           IF NOT EXISTS (SELECT 1 FROM jobs WHERE kind = 'ref.updated' AND state = 'ready')
           THEN NEW.run_at := now() + interval '3 seconds'; END IF;
           RETURN NEW; END $$;
         CREATE TRIGGER late BEFORE INSERT ON jobs FOR EACH ROW
           WHEN (NEW.kind = 'ref.updated') EXECUTE FUNCTION late();",
    );
    commit(&c, &w, "b.txt", "b\n", "Add b");
    let head = c.git.ok(&w, &["rev-parse", "HEAD"]).trim().to_owned();
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(
        &w,
        &["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"],
    );
    c.push(&w, &["topic", "main"]);
    c.push(&w, &[":topic"]);
    let m = c.wait_state(n, "merged");
    assert_eq!((&m["head_oid"], &m["revisions"]), (&json!(head), &json!(2)));
}

/// Keeps new pushes from being handled, as if the server was busy, until
/// [`handle_pushes`]. Recording the new version for the push's answer, which
/// usually comes first, fails meanwhile.
fn hold_pushes(c: &Ctx) {
    c.s.db.execute(
        "CREATE FUNCTION hold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
           NEW.run_at := now() + interval '1 day'; RETURN NEW; END $$;
         CREATE TRIGGER hold BEFORE INSERT ON jobs FOR EACH ROW
           WHEN (NEW.kind = 'ref.updated') EXECUTE FUNCTION hold();
         CREATE FUNCTION fail() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
           RAISE EXCEPTION 'not now'; END $$;
         CREATE TRIGGER fail BEFORE INSERT ON mr_revisions FOR EACH ROW
           EXECUTE FUNCTION fail();",
    );
}

fn handle_pushes(c: &Ctx, held: &str) {
    let waiting = "FROM jobs WHERE kind = 'ref.updated' AND run_at > now()";
    let count = format!("SELECT count(*)::text {waiting}");
    assert_eq!(c.s.db.query_one(&count), held);
    // Changing them releases them in their order.
    c.s.db.execute(
        "DROP TRIGGER fail ON mr_revisions;
         UPDATE jobs SET run_at = created_at WHERE kind = 'ref.updated' AND run_at > now();
         NOTIFY slath_jobs, 'default'",
    );
}

/// The source moves, the target gets it, and the source goes, each with a
/// push of its own, before the first of them is handled: what has landed is
/// the version from the first push, even if nothing has recorded it yet.
#[test]
fn conf_review_07_three_pushes_before_the_first_is_handled() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    hold_pushes(&c);
    commit(&c, &w, "b.txt", "b\n", "Add b");
    let head = c.git.ok(&w, &["rev-parse", "HEAD"]).trim().to_owned();
    c.push(&w, &["topic"]);
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(
        &w,
        &["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"],
    );
    c.push(&w, &["main"]);
    c.push(&w, &[":topic"]);
    handle_pushes(&c, "3");
    let m = c.wait_state(n, "merged");
    assert_eq!((&m["head_oid"], &m["revisions"]), (&json!(head), &json!(2)));
    let pusher = "SELECT n.name::text FROM mr_revisions r JOIN users u ON u.id = r.pushed_by
                    JOIN namespaces n ON n.id = u.namespace_id WHERE r.seq = 2";
    assert_eq!(c.s.db.query_one(pusher), "alice");
}

/// A push whose job fails at a later step is handled again. What it has
/// noted by then isn't noted twice.
#[test]
fn conf_review_07_a_push_that_is_handled_again_notes_nothing_twice() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    let id = |n: u8| format!("Change-Id: I{}", format!("{n:x}").repeat(40));
    for (n, file) in [(1, "a.txt"), (2, "b.txt"), (3, "c.txt")] {
        commit(&c, &w, file, "new\n", &format!("Add {file}\n\n{}", id(n)));
    }
    c.push(&w, &["topic"]);
    let mr = c.open_mr("topic");
    c.wait_changes(mr, &["active", "active", "active"]);
    // The first lands as it is, the second with other content.
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(&w, &["cherry-pick", "topic~2"]);
    commit(
        &c,
        &w,
        "b.txt",
        "other\n",
        &format!("Add b.txt\n\n{}", id(2)),
    );
    // With a second merge request, whose entry in the ledger fails once.
    c.git.ok(&w, &["switch", "-q", "-c", "other", "main~2"]);
    commit(&c, &w, "o.txt", "o\n", "Add o");
    c.push(&w, &["other"]);
    c.open_mr("other");
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.s.db.execute(
        "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
           IF EXISTS (SELECT 1 FROM mr_ledger WHERE kind = 'target_moved')
              AND EXISTS (SELECT 1 FROM jobs WHERE kind = 'ref.updated'
                             AND state = 'running' AND attempts < 2)
           THEN RAISE EXCEPTION 'not yet'; END IF;
           RETURN NEW; END $$;
         CREATE TRIGGER fails BEFORE INSERT ON mr_ledger FOR EACH ROW
           WHEN (NEW.kind = 'target_moved') EXECUTE FUNCTION fails();",
    );
    c.push(&w, &["main"]);
    let start = Instant::now();
    let done = "SELECT max(attempts)::text FROM jobs WHERE kind = 'ref.updated' AND state = 'done'";
    while c.s.db.query_one(done) != "2" {
        assert!(start.elapsed() < Duration::from_secs(60), "{}", c.s.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let noted = "SELECT string_agg(kind, ' ' ORDER BY kind) FROM (
                     SELECT kind FROM timeline_events WHERE kind LIKE '%landed'
                     UNION ALL SELECT kind FROM mr_ledger WHERE kind = 'target_moved') all_kinds";
    assert_eq!(
        c.s.db.query_one(noted),
        "changes_landed possibly_landed target_moved target_moved"
    );
}

#[test]
fn conf_review_07_target_and_source_deleted_in_one_push() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(&w, &["merge", "-q", "--ff-only", "topic"]);
    c.push(&w, &["main", ":topic"]);
    c.wait_state(n, "merged");
}

#[test]
fn conf_review_07_jj_push_of_the_target_bookmark_merges() {
    for (version, bin) in jj_binaries() {
        let c = Ctx::start();
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        seed(&c, &w);
        let jj = Jj::new(&version, &bin);
        let j = d.path().join("jj");
        jj.ok(d.path(), &["git", "clone", &c.url, j.to_str().unwrap()]);
        jj.ok(&j, &["new", "main"]);
        std::fs::write(j.join("a.txt"), "a\n").unwrap();
        jj.ok(&j, &["commit", "-m", "Add a"]);
        jj.ok(&j, &["bookmark", "create", "topic", "-r", "@-"]);
        jj.ok(&j, &["git", "push", "--bookmark", "topic"]);
        let n = c.open_mr("topic");
        c.wait_state(n, "open");
        jj.ok(&j, &["bookmark", "set", "main", "-r", "topic"]);
        jj.ok(&j, &["git", "push", "--bookmark", "main"]);
        c.wait_state(n, "merged");
    }
}

impl Ctx {
    fn stack(&self, n: i64) -> Value {
        self.api("GET", &format!("/merge-requests/{n}/stack"), None)
            .json()
    }

    /// Waits until the stack's change states are `states`, bottom first.
    fn wait_changes(&self, n: i64, states: &[&str]) -> Value {
        let start = Instant::now();
        loop {
            let s = self.stack(n);
            let now: Vec<&str> = s["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["change_state"].as_str().unwrap_or(""))
                .collect();
            if now == states {
                return s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "!{n}: {now:?}, not {states:?}\n{}",
                self.s.log()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[test]
fn conf_review_07_git_cherry_picks_land_change_by_change() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    commit(&c, &w, "b.txt", "b\n", "Add b");
    commit(&c, &w, "c.txt", "c\n", "Add c");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    c.wait_changes(n, &["active", "active", "active"]);

    // main moves, then the first two commits are picked onto it: new
    // commit IDs with the same patches. Git commits name no change.
    c.git.ok(&w, &["switch", "-q", "main"]);
    commit(&c, &w, "m.txt", "m\n", "Main moves");
    c.git.ok(&w, &["cherry-pick", "topic~2", "topic~1"]);
    c.push(&w, &["main"]);
    c.wait_changes(n, &["merged", "merged", "active"]);
    assert_eq!(c.mr(n)["state"], "open");
    assert!(c.page(n).contains("the rest is still open"));

    // Rebasing the branch drops the landed commits; they're reported as
    // landed, not removed, and stay merged.
    c.git.ok(&w, &["switch", "-q", "topic"]);
    c.git.ok(&w, &["rebase", "-q", "main"]);
    let out = c
        .git
        .cmd(&w)
        .args(["push", "--force", &c.url, "topic"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(err.matches(" landed").count(), 2, "{err}");
    assert!(!err.contains(" removed"), "{err}");
    let s = c.wait_changes(n, &["active"]);
    assert_eq!(s["removed"], json!([]), "{s}");

    // The last one lands too: the merge request is merged.
    c.git.ok(&w, &["switch", "-q", "main"]);
    c.git.ok(&w, &["cherry-pick", "topic"]);
    c.push(&w, &["main"]);
    c.wait_state(n, "merged");
}

/// A commit that differs from a change in whitespace only has the same
/// `git patch-id`, but it isn't what was proposed: nothing landed.
#[test]
fn conf_review_36_a_change_of_whitespace_lands_nothing() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.py", "if ok:\n    run()\n", "Add a");
    commit(&c, &w, "b.txt", "b\n", "Add b");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    c.wait_changes(n, &["active", "active"]);
    c.git.ok(&w, &["switch", "-q", "main"]);
    commit(&c, &w, "a.py", "if ok:\n  run()\n", "Add a");
    c.push(&w, &["main"]);
    // The second change, picked as it is, lands: by then the first commit
    // was looked at, too.
    c.git.ok(&w, &["cherry-pick", "topic"]);
    c.push(&w, &["main"]);
    c.wait_changes(n, &["active", "merged"]);
    assert_eq!(c.mr(n)["state"], "open");
}

/// A rebase merge in Slath of a merge request whose bottom changes landed
/// by cherry-picks leaves them out instead of writing empty commits.
#[test]
fn conf_review_07_rebases_leave_out_changes_that_landed() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
    commit(&c, &w, "a.txt", "a\n", "Add a");
    commit(&c, &w, "b.txt", "b\n", "Add b");
    c.push(&w, &["topic"]);
    let n = c.open_mr("topic");
    c.wait_changes(n, &["active", "active"]);
    c.git.ok(&w, &["switch", "-q", "main"]);
    commit(&c, &w, "m.txt", "m\n", "Main moves");
    c.git.ok(&w, &["cherry-pick", "topic~1"]);
    c.push(&w, &["main"]);
    c.wait_changes(n, &["merged", "active"]);
    // A push that still has it says so.
    c.git.ok(&w, &["switch", "-q", "topic"]);
    commit(&c, &w, "b.txt", "b, edited\n", "Edit b");
    let out = c
        .git
        .cmd(&w)
        .args(["push", &c.url, "topic"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains(" already landed in main; rebase onto it to drop it, or use Update branch: "),
        "{err}"
    );
    c.wait_changes(n, &["merged", "active", "active"]);
    let head = c.mr(n)["head_oid"].as_str().unwrap().to_owned();
    let r = c.api(
        "POST",
        &format!("/merge-requests/{n}/merge"),
        Some(json!({"strategy": "rebase", "expected_head_oid": head, "delete_source": false})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let log = c
        .git
        .ok(&c.s.repo_path(&DEMO), &["log", "--format=%s", "main"]);
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["Edit b", "Add b", "Add a", "Main moves", "init"],
        "{log}"
    );
}

#[test]
fn conf_review_07_jj_push_of_main_with_two_of_three_changes() {
    for (version, bin) in jj_binaries() {
        let c = Ctx::start();
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        seed(&c, &w);
        let jj = Jj::new(&version, &bin);
        let j = d.path().join("jj");
        jj.ok(d.path(), &["git", "clone", &c.url, j.to_str().unwrap()]);
        jj.ok(&j, &["new", "main"]);
        for f in ["a", "b", "c"] {
            std::fs::write(j.join(format!("{f}.txt")), format!("{f}\n")).unwrap();
            jj.ok(&j, &["commit", "-m", &format!("Add {f}")]);
        }
        jj.ok(&j, &["bookmark", "create", "topic", "-r", "@-"]);
        jj.ok(&j, &["git", "push", "--bookmark", "topic"]);
        let n = c.open_mr("topic");
        c.wait_changes(n, &["active", "active", "active"]);
        // An unrelated merge request, made with Git.
        c.git.ok(&w, &["switch", "-q", "-c", "other", "main"]);
        commit(&c, &w, "o.txt", "o\n", "Other");
        c.push(&w, &["other"]);
        let other = c.open_mr("other");

        // Someone else moved main; the stack is rebased onto it (same
        // patches, the same change IDs), and "Add c" is edited on the way.
        c.git.ok(&w, &["switch", "-q", "main"]);
        commit(&c, &w, "m.txt", "m\n", "Main moves");
        c.push(&w, &["main"]);
        jj.ok(&j, &["git", "fetch"]);
        jj.ok(&j, &["rebase", "-b", "topic", "-d", "main@origin"]);
        jj.ok(&j, &["edit", "topic"]);
        std::fs::write(j.join("c.txt"), "c, edited\n").unwrap();
        jj.ok(&j, &["new"]);
        jj.ok(&j, &["bookmark", "set", "main", "-r", "topic"]);
        jj.ok(&j, &["git", "push", "--bookmark", "main"]);

        // "Add a" and "Add b" landed as reviewed; "Add c" names its change
        // but brings another patch, so it isn't merged.
        c.wait_changes(n, &["merged", "merged", "active"]);
        assert_eq!(c.mr(n)["state"], "open", "{version}");
        let start = Instant::now();
        while !c.page(n).contains("possibly landed with modifications") {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "{version}: no hint"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(c.mr(other)["state"], "open", "{version}");
        c.wait_changes(other, &["active"]);
    }
}
