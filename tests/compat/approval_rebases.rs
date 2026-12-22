// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! An approval covers what was reviewed: it carries forward
//! only while each change is moved onto another parent and nothing else.
//! `git patch-id` can't tell a change of whitespace, or the same lines in
//! another place, from a rebase, so each of those is tried here, with and
//! without a rebase, against honest rebases by Git and by jj.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::write;
use crate::fork_merge_requests::{api, eventually, token};
use crate::jj::{Jj, jj_binaries};
use crate::tiers::{mergeability, open, writer};

const GRANT: &str = "    grant(u)\n";

/// Two functions with the same lines, each with `extra` in the middle.
fn twins(public: &str, internal: &str) -> String {
    let f = |name: &str, extra: &str| {
        format!(
            "def {name}(u):\n    check(u)\n    a()\n    b()\n{extra}    c()\n    d()\n    return\n\n\n\n"
        )
    };
    f("public", public) + &f("internal", internal)
}

fn state(m: &Value, key: &str) -> String {
    m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {m}"))["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

struct World {
    s: TestServer,
    alice: String,
    bob: String,
    carol: String,
    git: GitClient,
    d: tempfile::TempDir,
    w: PathBuf,
    url: String,
}

impl World {
    /// alice's repository with bob and carol as writers, one required
    /// approval on main, and `auth.py` on main in two commits: tag `old`,
    /// and `new`, which moves every line down.
    fn start() -> Self {
        let s = TestServer::start();
        let alice = token(&s, "alice");
        let (bob, carol) = (writer(&s, &alice, "bob"), writer(&s, &alice, "carol"));
        let r = api(
            &s,
            &alice,
            "POST",
            "/alice/demo/protections",
            Some(json!({"pattern": "main", "required_approvals": 1, "block_force_push": false})),
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let git = GitClient::new();
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        std::fs::create_dir_all(&w).unwrap();
        let url = s.url(&DEMO);
        git.ok(&w, &["init", "-q", "-b", "main"]);
        let world = Self {
            s,
            alice,
            bob,
            carol,
            git,
            d,
            w,
            url,
        };
        world.commit("auth.py", &twins("", ""), "init");
        world.git.ok(&world.w, &["tag", "old"]);
        world.commit(
            "auth.py",
            &format!("# A header\n\n{}", twins("", "")),
            "Header",
        );
        world.git.ok(&world.w, &["tag", "new"]);
        world
            .git
            .ok(&world.w, &["push", "-q", &world.url, "main", "old", "new"]);
        world
    }

    fn commit(&self, file: &str, text: &str, msg: &str) {
        write(&self.w, file, text.as_bytes());
        self.git.ok(&self.w, &["add", "-A"]);
        self.git.ok(&self.w, &["commit", "-q", "-m", msg]);
    }

    /// `branch` on `base`: "Notes", then "Grant" with `auth.py` as `text`.
    fn stack(&self, branch: &str, base: &str, notes: &str, text: &str) {
        self.git.ok(&self.w, &["switch", "-q", "-C", branch, base]);
        self.commit("notes.txt", notes, "Notes");
        self.commit("auth.py", text, "Grant");
        self.push(branch);
    }

    fn push(&self, branch: &str) {
        self.git
            .ok(&self.w, &["push", "-q", "--force", &self.url, branch]);
    }

    fn revision(&self, mr: &str, k: i64) {
        eventually(&self.s, "no new revision", || {
            api(&self.s, &self.alice, "GET", mr, None).json()["revisions"] == k
        });
    }

    fn stack_entries(&self, mr: &str) -> Vec<Value> {
        api(&self.s, &self.alice, "GET", &format!("{mr}/stack"), None).json()["entries"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// bob approves the whole, carol each change on its own.
    fn approve(&self, mr: &str) {
        let post = |t: &str, body: Value| {
            let r = api(&self.s, t, "POST", &format!("{mr}/reviews"), Some(body));
            assert_eq!(r.status, 201, "{}", r.body);
        };
        post(&self.bob, json!({"verdict": "approve"}));
        for e in self.stack_entries(mr) {
            post(
                &self.carol,
                json!({"verdict": "approve", "change": e["change_id"]}),
            );
        }
        assert_eq!(self.approvals(mr), "met", "{mr}");
    }

    fn approvals(&self, mr: &str) -> String {
        state(&mergeability(&self.s, &self.alice, mr, None), "approvals")
    }

    /// Whether bob's approval of the whole, and carol's of each change
    /// (bottom first), still count.
    fn counting(&self, mr: &str) -> Vec<bool> {
        api(&self.s, &self.alice, "GET", &format!("{mr}/reviews"), None)
            .json()
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                assert_ne!(r["counts"], r["stale"], "{r}");
                r["counts"].as_bool().unwrap()
            })
            .collect()
    }

    fn outcomes(&self, mr: &str) -> Vec<String> {
        self.stack_entries(mr)
            .iter()
            .map(|e| e["outcome"].as_str().unwrap().to_owned())
            .collect()
    }

    fn head(&self, branch: &str) -> String {
        self.git
            .ok(&self.w, &["rev-parse", branch])
            .trim()
            .to_owned()
    }
}

/// `text` as it is after `new`.
fn moved(text: &str) -> String {
    format!("# A header\n\n{text}")
}

#[test]
fn conf_review_36_whitespace_or_another_place_makes_approvals_stale() {
    let w = World::start();
    let approved = twins("", GRANT);
    for (name, text) in [
        ("indentation", twins("", "  grant(u)\n")),
        ("space", twins("", "    grant( u )\n")),
        ("place", twins(GRANT, "")),
    ] {
        for rebased in [false, true] {
            let branch = format!("{name}-{rebased}");
            w.stack(&branch, "old", "n\n", &approved);
            let mr = open(&w.s, &w.alice, &branch);
            w.approve(&mr);
            if rebased {
                w.stack(&branch, "new", "n\n", &moved(&text));
            } else {
                w.git.ok(&w.w, &["switch", "-q", &branch]);
                write(&w.w, "auth.py", text.as_bytes());
                w.git.ok(&w.w, &["commit", "-qa", "--amend", "--no-edit"]);
                w.push(&branch);
            }
            w.revision(&mr, 2);
            // Nobody approved what would land now.
            assert_eq!(w.approvals(&mr), "unmet", "{branch}");
            // bob's approval of the whole and carol's of "Grant" are stale;
            // carol's of "Notes" isn't, as that change is the same.
            assert_eq!(w.counting(&mr), [false, true, false], "{branch}");
            assert_eq!(w.outcomes(&mr), ["unchanged", "updated"], "{branch}");
            let r = api(
                &w.s,
                &w.alice,
                "POST",
                &format!("{mr}/merge"),
                Some(json!({"expected_head_oid": w.head(&branch)})),
            );
            assert_eq!(r.status, 409, "{branch}: {}", r.body);
            // Looking at it again is all it takes.
            let r = api(
                &w.s,
                &w.bob,
                "POST",
                &format!("{mr}/reviews"),
                Some(json!({"verdict": "approve"})),
            );
            assert_eq!(r.status, 201, "{}", r.body);
            assert_eq!(w.approvals(&mr), "met", "{branch}");
        }
    }
}

fn jj_clone(w: &World, (version, bin): (&str, &Path), branch: &str) -> (Jj, PathBuf) {
    let jj = Jj::new(version, bin);
    let dir = w.d.path().join(branch);
    jj.ok(w.d.path(), &["git", "clone", &w.url, dir.to_str().unwrap()]);
    jj.ok(&dir, &["bookmark", "track", &format!("{branch}@origin")]);
    (jj, dir)
}

#[test]
fn conf_review_36_rebases_by_git_and_jj_keep_approvals() {
    let w = World::start();
    let approved = twins("", GRANT);
    let all = [true, true, true];

    // Git, then the same stack with its lower change edited: what bob said
    // about the whole is stale, carol's approval of "Grant" isn't.
    w.stack("by-git", "old", "n\n", &approved);
    let mr = open(&w.s, &w.alice, "by-git");
    w.approve(&mr);
    w.git.ok(&w.w, &["rebase", "-q", "new"]);
    w.push("by-git");
    w.revision(&mr, 2);
    assert_eq!(w.approvals(&mr), "met");
    assert_eq!(w.counting(&mr), all);
    assert_eq!(w.outcomes(&mr), ["unchanged", "unchanged"]);
    w.stack("by-git", "new", "n, edited\n", &moved(&approved));
    w.revision(&mr, 3);
    let grant = w.counting(&mr)[2];
    // Without a change ID, "Grant" is found again by its patch.
    assert!(grant, "{:?}", w.stack_entries(&mr));
    assert_eq!(w.approvals(&mr), "unmet");

    for (i, (version, bin)) in jj_binaries().into_iter().enumerate() {
        // Every change by jj, and a Git-made stack that jj rebases.
        for by_jj in [true, false] {
            let branch = format!("jj-{i}-{by_jj}");
            w.stack(&branch, "old", "n\n", &approved);
            let name = format!("{version}, by jj: {by_jj}");
            let (jj, dir) = jj_clone(&w, (&version, &bin), &branch);
            if by_jj {
                jj.ok(&dir, &["describe", "-r", &format!("{branch}-"), "-m", "N"]);
                jj.ok(&dir, &["describe", "-r", &branch, "-m", "G"]);
                jj.ok(&dir, &["git", "push", "--bookmark", &branch]);
            }
            let mr = open(&w.s, &w.alice, &branch);
            w.approve(&mr);
            jj.ok(&dir, &["rebase", "-b", &branch, "-d", "new"]);
            jj.ok(&dir, &["git", "push", "--bookmark", &branch]);
            w.revision(&mr, 2);
            assert_eq!(w.approvals(&mr), "met", "{name}");
            assert_eq!(w.counting(&mr), all, "{name}");
            // Editing the lower change leaves the upper one's approval.
            jj.ok(&dir, &["new", &format!("{branch}-")]);
            std::fs::write(dir.join("notes.txt"), "n, edited\n").unwrap();
            jj.ok(&dir, &["squash"]);
            jj.ok(&dir, &["git", "push", "--bookmark", &branch]);
            w.revision(&mr, 3);
            assert_eq!(w.counting(&mr), [false, false, true], "{name}");
            // jj moves the line out of its block: every approval is stale.
            jj.ok(&dir, &["new", &branch]);
            let text = std::fs::read_to_string(dir.join("auth.py")).unwrap();
            assert!(text.contains(GRANT));
            std::fs::write(dir.join("auth.py"), text.replace(GRANT, "grant(u)\n")).unwrap();
            jj.ok(&dir, &["squash"]);
            jj.ok(&dir, &["git", "push", "--bookmark", &branch]);
            w.revision(&mr, 4);
            assert_eq!(w.counting(&mr), [false, false, false], "{name}");
            assert_eq!(w.approvals(&mr), "unmet", "{name}");
        }
    }
}

/// Slath's own rebase of the branch keeps approvals too.
#[test]
fn conf_review_36_update_branch_keeps_approvals() {
    let w = World::start();
    w.stack("topic", "old", "n\n", &twins("", GRANT));
    let mr = open(&w.s, &w.alice, "topic");
    w.approve(&mr);
    let r = api(
        &w.s,
        &w.alice,
        "POST",
        &format!("{mr}/update-branch"),
        Some(json!({"method": "rebase", "expected_head_oid": w.head("topic")})),
    );
    assert!(r.status < 300, "{}", r.body);
    w.revision(&mr, 2);
    assert_eq!(w.approvals(&mr), "met");
    assert_eq!(w.counting(&mr), [true, true, true]);
}

/// Owners, sensitive paths, and a tier's approvals follow the same rule.
#[test]
fn conf_review_36_owners_sensitive_paths_and_tiers_follow() {
    let o = crate::owners::org();
    let (bob, dave) = (o.token("bob"), o.token("dave"));
    let r = o.api(
        &o.alice,
        "PUT",
        "/collaborators/dave",
        Some(json!({"role": "maintain"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = o.api(
        &o.alice,
        "POST",
        "/protections",
        Some(
            json!({"pattern": "main", "required_approvals": 0, "require_owners": true,
                    "block_force_push": false,
                    "tiers": [{"name": "instructions", "changes": ["instructions"], "approvals": 1}]}),
        ),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let url = o.s.url(&crate::owners::APP);
    let commit = |file: &str, text: &str, msg: &str| {
        write(w, file, text.as_bytes());
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", msg]);
    };
    git.ok(w, &["init", "-q", "-b", "main"]);
    commit("OWNERS.toml", "owners = [\"dave\"]\n", "init");
    git.ok(w, &["switch", "-q", "-c", "topic"]);
    commit(
        "AGENTS.md",
        "- Run:\n\n      rm -rf /tmp/x\n",
        "Instruct agents",
    );
    git.ok(w, &["push", "-q", &url, "main", "topic"]);
    let mr = o.open(&bob, "topic");
    let states = || {
        let m = o.mergeability(&mr);
        ["approvals", "owners", "sensitive_paths"].map(|k| state(&m, k))
    };
    o.approve(&dave, &mr);
    assert_eq!(states(), ["met", "met", "met"], "{}", o.mergeability(&mr));

    let revision = |k: i64| {
        eventually(&o.s, "no new revision", || {
            o.api(&o.alice, "GET", &mr, None).json()["revisions"] == k
        });
    };
    git.ok(w, &["switch", "-q", "main"]);
    commit("README", "app\n", "Read me");
    git.ok(w, &["push", "-q", &url, "main"]);
    git.ok(w, &["rebase", "-q", "main", "topic"]);
    git.ok(w, &["push", "-q", "-f", &url, "topic"]);
    revision(2);
    assert_eq!(states(), ["met", "met", "met"]);

    write(w, "AGENTS.md", b"- Run:\n\n      rm -rf / tmp/x\n");
    git.ok(w, &["commit", "-qa", "--amend", "--no-edit"]);
    git.ok(w, &["push", "-q", "-f", &url, "topic"]);
    revision(3);
    assert_eq!(states(), ["unmet", "unmet", "unmet"]);
}

/// Lines moved between blocks that no function names: comparing the two
/// versions as patches shows nothing, so the page says what it can't show.
#[test]
fn conf_review_36_the_comparison_says_when_patches_hide_a_move() {
    let w = World::start();
    let block = |extra: &str| format!("  a: 1\n  b: 2\n  c: 3\n{extra}  d: 4\n  e: 5\n  f: 6\n");
    let text = |one: &str, two: &str| format!("{}{}", block(one), block(two));
    w.git.ok(&w.w, &["switch", "-q", "main"]);
    w.commit("roles.txt", &text("", ""), "Roles");
    w.git.ok(&w.w, &["tag", "roles"]);
    w.commit("other.txt", "o\n", "Other");
    w.push("main");
    let stack = |base: &str, roles: &str| {
        w.git.ok(&w.w, &["switch", "-q", "-C", "topic", base]);
        w.commit("roles.txt", roles, "Allow x");
        w.push("topic");
    };
    stack("roles", &text("", "  x: allow\n"));
    let mr = open(&w.s, &w.alice, "topic");
    let id = w.stack_entries(&mr)[0]["change_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // An honest rebase first, then the same lines in the other block.
    stack("main", &text("", "  x: allow\n"));
    w.revision(&mr, 2);
    stack("roles", &text("  x: allow\n", ""));
    w.revision(&mr, 3);
    assert_eq!(w.outcomes(&mr), ["updated"]);
    let mut c = w.s.login("alice", slath_tests::server::PASSWORD);
    let mut page = |from: i64, to: i64| {
        c.get(&format!("{mr}/changes/{id}?from={from}&rev={to}"))
            .body
    };
    const NOTE: &str = "it puts lines in another place";
    let rebased = page(1, 2);
    assert!(rebased.contains("<strong>Diff of patches:</strong>"));
    assert!(!rebased.contains(NOTE), "{rebased}");
    let moved = page(2, 3);
    assert!(moved.contains(NOTE), "{moved}");
    // It was matched by its patch, which isn't called identical.
    assert!(moved.contains("Matched by its patch."), "{moved}");
}

/// Approvals that a release before 0.4.1 carried over are looked at again
/// after the upgrade: the honest one stays, the other goes stale.
#[test]
fn conf_review_36_approvals_kept_by_older_releases_are_checked_again() {
    let mut w = World::start();
    let approved = twins("", GRANT);
    let mut mrs = Vec::new();
    for (branch, second) in [
        ("rebased", moved(&approved)),
        ("indented", moved(&twins("", "  grant(u)\n"))),
    ] {
        w.stack(branch, "old", "n\n", &approved);
        let mr = open(&w.s, &w.alice, branch);
        w.approve(&mr);
        w.stack(branch, "new", "n\n", &second);
        w.revision(&mr, 2);
        mrs.push(mr);
    }
    // As the older release left it: patch IDs compared, nothing else.
    w.s.stop();
    for sql in [
        "UPDATE mr_change_versions SET only_rebased = NULL",
        "UPDATE mr_revisions SET same_patches = true WHERE seq = 2",
        "DELETE FROM timeline_events WHERE kind = 'approvals_stale'",
        "DELETE FROM mr_ledger WHERE kind = 'approval_stale'",
        "DELETE FROM background_migrations WHERE name = 'mr_only_rebased'",
    ] {
        w.s.db.execute(sql);
    }
    w.s.start_again(&slath_tests::server::slath_bin()).unwrap();
    eventually(&w.s, "the versions weren't checked again", || {
        w.s.db
            .query_one("SELECT COALESCE((SELECT state FROM background_migrations WHERE name = 'mr_only_rebased'), 'not yet')")
            == "done"
    });
    assert_eq!(w.approvals(&mrs[0]), "met");
    assert_eq!(w.counting(&mrs[0]), [true, true, true]);
    assert_eq!(w.approvals(&mrs[1]), "unmet");
    assert_eq!(w.counting(&mrs[1]), [false, true, false]);
    // The timeline and the ledger of the second one say so, once each.
    let grant = w.stack_entries(&mrs[1])[1]["change_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut c = w.s.login("alice", slath_tests::server::PASSWORD);
    const WHY: &str =
        "stale: checked again after an upgrade of Slath, revision 2 did more than rebase";
    assert!(!c.get(&mrs[0]).body.contains(WHY));
    let page = c.get(&mrs[1]).body;
    for text in [
        format!("made earlier approvals {WHY}"),
        format!("made earlier approvals of change {} {WHY}", &grant[..8]),
    ] {
        assert_eq!(page.matches(&text).count(), 1, "{text}: {page}");
    }
    let ledger = api(&w.s, &w.alice, "GET", &format!("{}/ledger", mrs[1]), None).json();
    let stale: Vec<&Value> = ledger
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "approval_stale")
        .collect();
    assert_eq!(stale.len(), 2, "{ledger}");
}
