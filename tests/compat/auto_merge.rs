// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge when ready (REVIEW-09): it merges exactly once, as whoever set it,
//! when the last requirement is met; a revision pushed by anyone else
//! cancels it and the setter hears about it; their own pushes don't. Only
//! the commit that the setter has seen merges (REVIEW-38).

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::fork_merge_requests::{api, commit, eventually, token};
use crate::jj::{Jj, jj_binaries};

fn mr(s: &TestServer, t: &str, n: i64) -> Value {
    api(
        s,
        t,
        "GET",
        &format!("/alice/demo/merge-requests/{n}"),
        None,
    )
    .json()
}

fn open(s: &TestServer, t: &str, branch: &str, target: &str) -> (i64, String) {
    let r = api(
        s,
        t,
        "POST",
        "/alice/demo/merge-requests",
        Some(
            json!({"source_branch": branch, "target_branch": target, "title": format!("Merge {branch}")}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    eventually(s, "no first revision", || mr(s, t, n)["revisions"] == 1);
    (n, mr(s, t, n)["head_oid"].as_str().unwrap().to_owned())
}

fn auto(s: &TestServer, t: &str, n: i64, body: Option<Value>) -> slath_tests::http::Resp {
    let method = if body.is_some() { "PUT" } else { "DELETE" };
    api(
        s,
        t,
        method,
        &format!("/alice/demo/merge-requests/{n}/auto-merge"),
        body,
    )
}

fn push(git: &GitClient, w: &Path, url: &str, branch: &str, file: &str) {
    git.ok(w, &["switch", "-q", branch]);
    commit(git, w, file);
    git.ok(w, &["push", "-q", url, branch]);
}

/// What turns it on for the commit that the merge request has now.
fn seen(s: &TestServer, t: &str, n: i64) -> Value {
    json!({"expected_head_oid": mr(s, t, n)["head_oid"]})
}

/// Notifications of `user` about merge when ready, by reason.
fn auto_merge_notices(s: &TestServer, user: &str) -> i64 {
    s.db.query_one(&format!(
        "SELECT count(*)::text FROM notifications n JOIN users u ON u.id = n.user_id
         JOIN namespaces ns ON ns.id = u.namespace_id
         WHERE ns.name = '{user}' AND n.reason = 'auto_merge_result'"
    ))
    .parse()
    .unwrap()
}

#[test]
fn conf_review_09_merge_when_ready_merges_once_and_cancels_on_a_foreign_push() {
    let s = TestServer::start();
    for u in ["bob", "carol", "dave"] {
        s.create_user(u, PASSWORD, false);
    }
    let alice = token(&s, "alice");
    let (bob, carol, dave) = (token(&s, "bob"), token(&s, "carol"), token(&s, "dave"));
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    let url = s.url(&DEMO);
    std::fs::create_dir_all(&w).unwrap();
    git.ok(&w, &["init", "-q", "-b", "main"]);
    commit(&git, &w, "README");
    git.ok(&w, &["push", "-q", &url, "main", "main:release"]);
    for (method, path, body) in [
        ("PATCH", "/alice/demo", json!({"visibility": "public"})),
        (
            "PUT",
            "/alice/demo/collaborators/bob",
            json!({"role": "write"}),
        ),
        (
            "PUT",
            "/alice/demo/collaborators/carol",
            json!({"role": "write"}),
        ),
        (
            "POST",
            "/alice/demo/protections",
            json!({"pattern": "main", "required_approvals": 1, "required_status_contexts": ["ci"]}),
        ),
    ] {
        let r = api(&s, &alice, method, path, Some(body));
        assert!(r.status < 300, "{path}: {}", r.body);
    }
    for b in ["ready", "foreign", "own"] {
        git.ok(&w, &["switch", "-q", "-c", b, "main"]);
        commit(&git, &w, &format!("{b}.txt"));
        git.ok(&w, &["push", "-q", &url, b]);
    }

    // Set while requirements are missing: nothing happens yet.
    let (n, head) = open(&s, &alice, "ready", "main");
    let r = auto(&s, &dave, n, Some(json!({})));
    assert_eq!(r.status, 403, "readers can't set it: {}", r.body);
    let body = json!({"strategy": "merge-commit", "expected_head_oid": head});
    let r = auto(&s, &alice, n, Some(body));
    assert_eq!(r.status, 200, "{}", r.body);
    let m = r.json();
    assert_eq!(m["state"], "open");
    assert_eq!(m["auto_merge"]["strategy"], "merge-commit", "{m}");
    assert_eq!(m["auto_merge"]["set_by"], "alice");
    crate::fork_merge_requests::the_list_agrees(&s, &alice);
    let r = api(
        &s,
        &bob,
        "POST",
        &format!("/alice/demo/merge-requests/{n}/reviews"),
        Some(json!({"verdict": "approve"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let status = |state: &str| {
        let r = api(
            &s,
            &carol,
            "POST",
            &format!("/alice/demo/statuses/{head}"),
            Some(json!({"state": state, "context": "ci"})),
        );
        assert!(r.status < 300, "{}", r.body);
    };
    status("pending");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(mr(&s, &alice, n)["state"], "open");
    // The last requirement: it merges, once, as alice.
    status("success");
    eventually(&s, "not merged when ready", || {
        mr(&s, &alice, n)["state"] == "merged"
    });
    let main = git
        .ok(&s.repo_path(&DEMO), &["rev-parse", "main"])
        .trim()
        .to_owned();
    assert_eq!(
        git.ok(&s.repo_path(&DEMO), &["rev-parse", "main^2"]).trim(),
        head
    );
    assert!(mr(&s, &alice, n)["auto_merge"].is_null());
    status("success");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        git.ok(&s.repo_path(&DEMO), &["rev-parse", "main"]).trim(),
        main,
        "merged only once"
    );
    let merged_events: i64 =
        s.db.query_one("SELECT count(*)::text FROM timeline_events WHERE kind = 'merged'")
            .parse()
            .unwrap();
    assert_eq!(merged_events, 1);
    eventually(&s, "alice not told", || {
        auto_merge_notices(&s, "alice") == 1
    });

    // Bob sets it; alice pushes: cancelled, and bob hears about it.
    let (n, _) = open(&s, &alice, "foreign", "release");
    // An open merge request into an unprotected branch merges right away
    // when everything is met, so require an approval there first.
    let r = api(
        &s,
        &alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({"pattern": "release", "required_approvals": 1})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = auto(&s, &bob, n, Some(seen(&s, &bob, n)));
    assert_eq!(r.status, 200, "{}", r.body);
    push(&git, &w, &url, "foreign", "foreign-2.txt");
    eventually(&s, "not cancelled by alice's push", || {
        mr(&s, &alice, n)["auto_merge"].is_null()
    });
    let page = s
        .login("bob", PASSWORD)
        .get(&format!("/alice/demo/merge-requests/{n}"))
        .body;
    assert!(
        page.contains("cancelled merging when ready by pushing a new revision"),
        "{page}"
    );
    eventually(&s, "bob not told", || auto_merge_notices(&s, "bob") == 1);

    // Alice's own push keeps hers; the setter or a writer can cancel it.
    let (n, _) = open(&s, &alice, "own", "release");
    let body = seen(&s, &alice, n);
    assert_eq!(auto(&s, &alice, n, Some(body)).status, 200);
    push(&git, &w, &url, "own", "own-2.txt");
    eventually(&s, "no second revision", || {
        mr(&s, &alice, n)["revisions"] == 2
    });
    assert_eq!(mr(&s, &alice, n)["auto_merge"]["set_by"], "alice");
    assert_eq!(auto(&s, &dave, n, None).status, 403);
    assert_eq!(auto(&s, &carol, n, None).status, 204);
    assert!(mr(&s, &alice, n)["auto_merge"].is_null());

    // Requirements met already: setting it merges right away.
    let body = seen(&s, &alice, n);
    assert_eq!(auto(&s, &alice, n, Some(body)).status, 200);
    let r = api(
        &s,
        &bob,
        "POST",
        &format!("/alice/demo/merge-requests/{n}/reviews"),
        Some(json!({"verdict": "approve"})),
    );
    assert!(r.status < 300, "{}", r.body);
    eventually(&s, "not merged after the approval", || {
        mr(&s, &alice, n)["state"] == "merged"
    });
}

#[test]
fn conf_review_09_merge_when_ready_in_the_ui() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    let url = s.url(&DEMO);
    std::fs::create_dir_all(&w).unwrap();
    git.ok(&w, &["init", "-q", "-b", "main"]);
    commit(&git, &w, "README");
    git.ok(&w, &["push", "-q", &url, "main"]);
    let r = api(
        &s,
        &alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({"pattern": "main", "required_approvals": 1})),
    );
    assert!(r.status < 300, "{}", r.body);
    git.ok(&w, &["switch", "-q", "-c", "topic"]);
    commit(&git, &w, "a.txt");
    git.ok(&w, &["push", "-q", &url, "topic"]);
    let (n, head) = open(&s, &alice, "topic", "main");
    let page = format!("/alice/demo/merge-requests/{n}");
    let mut web = s.login("alice", PASSWORD);
    let body = web.get(&page).body;
    assert!(
        body.contains(">Turn on<span class=\"visually-hidden\"> merge when ready</span></button>"),
        "{body}"
    );
    let field = format!("name=\"expected_head_oid\" value=\"{head}\"");
    assert!(body.contains(&field), "{body}");
    let mut turn_on = |head: &str| {
        let fields = [("strategy", "rebase"), ("expected_head_oid", head)];
        slath_tests::http::submit(&mut web, &page, &format!("{page}/auto-merge"), &fields)
    };
    // The page was older than the merge request.
    let r = turn_on(&"1".repeat(40));
    assert!(
        r.body
            .contains("The merge request changed since you looked: it&#39;s at revision 1 now."),
        "{}",
        r.body
    );
    let r = turn_on(&head);
    assert_eq!(r.status, 303, "{}", r.body);
    let body = web.get(&format!("{page}?status=auto_merge")).body;
    assert!(
        body.contains("It merges (rebase) as soon as every requirement is met."),
        "{body}"
    );
    assert!(
        body.contains("set this to merge when ready (rebase)"),
        "{body}"
    );
    let r = slath_tests::http::submit(&mut web, &page, &format!("{page}/auto-merge/cancel"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let body = web.get(&page).body;
    assert!(
        body.contains(">Turn on<span class=\"visually-hidden\"> merge when ready</span></button>"),
        "{body}"
    );
    assert!(body.contains("cancelled merging when ready"), "{body}");
}

/// The demo repository with a protected `main` that needs an approval, a
/// working copy of it, and the tokens of alice and bob, who may write.
fn protected(s: &TestServer, git: &GitClient, w: &Path) -> (String, String) {
    s.create_user("bob", PASSWORD, false);
    let (alice, bob) = (token(s, "alice"), token(s, "bob"));
    std::fs::create_dir_all(w).unwrap();
    git.ok(w, &["init", "-q", "-b", "main"]);
    commit(git, w, "README");
    git.ok(w, &["push", "-q", &s.url(&DEMO), "main"]);
    for (method, path, body) in [
        ("PUT", "/collaborators/bob", json!({"role": "write"})),
        (
            "POST",
            "/protections",
            json!({"pattern": "main", "required_approvals": 1}),
        ),
    ] {
        let r = api(s, &alice, method, &format!("/alice/demo{path}"), Some(body));
        assert!(r.status < 300, "{path}: {}", r.body);
    }
    (alice, bob)
}

fn approve(s: &TestServer, t: &str, n: i64) {
    let r = api(
        s,
        t,
        "POST",
        &format!("/alice/demo/merge-requests/{n}/reviews"),
        Some(json!({"verdict": "approve"})),
    );
    assert!(r.status < 300, "{}", r.body);
}

#[test]
fn conf_review_38_merge_when_ready_merges_only_what_was_seen() {
    let s = TestServer::start();
    let (git, d) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (w, url) = (d.path().join("w"), s.url(&DEMO));
    let (alice, bob) = protected(&s, &git, &w);
    s.create_user("carol", PASSWORD, false);
    let carol = token(&s, "carol");
    let r = api(
        &s,
        &alice,
        "PUT",
        "/alice/demo/collaborators/carol",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    git.ok(&w, &["switch", "-q", "-c", "topic"]);
    commit(&git, &w, "a.txt");
    git.ok(&w, &["push", "-q", &url, "topic"]);
    let (n, first) = open(&s, &alice, "topic", "main");
    let revision = |seq: i64| {
        let mut m = Value::Null;
        eventually(&s, "no new revision", || {
            m = mr(&s, &alice, n);
            m["revisions"] == seq
        });
        m
    };

    // Without the commit, nobody knows what was seen.
    let r = auto(&s, &bob, n, Some(json!({"strategy": "merge-commit"})));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("expected_head_oid"), "{}", r.body);
    // Alice pushes while bob is still looking at the first commit.
    push(&git, &w, &url, "topic", "b.txt");
    let second = revision(2)["head_oid"].as_str().unwrap().to_owned();
    let r = auto(&s, &bob, n, Some(json!({"expected_head_oid": first})));
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["code"], "head_moved", "{}", r.body);
    assert!(mr(&s, &alice, n)["auto_merge"].is_null());
    let r = auto(&s, &bob, n, Some(json!({"expected_head_oid": second})));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["auto_merge"]["head_oid"], second, "{}", r.body);

    // Whoever sees the revision of a foreign push sees it cancelled, too.
    push(&git, &w, &url, "topic", "c.txt");
    let m = revision(3);
    assert!(m["auto_merge"].is_null(), "{m}");

    // Even if it were still on for the second commit, the third doesn't
    // merge when its last requirement is met.
    let on = |head: &str| {
        s.db.execute(&format!(
            "UPDATE merge_requests SET auto_merge_strategy = 'merge-commit', auto_merge_set_at = now(),
                 auto_merge_by = (SELECT u.id FROM users u JOIN namespaces n ON n.id = u.namespace_id
                                  WHERE n.name = 'bob'),
                 auto_merge_head_oid = '{head}'
             WHERE number = {n}"
        ));
    };
    let checks = || {
        s.db.query_one(
            "SELECT count(*)::text FROM jobs WHERE kind = 'mr.auto_merge' AND state = 'done'",
        )
        .parse::<i64>()
        .unwrap()
    };
    on(&second);
    let before = checks();
    approve(&s, &carol, n);
    eventually(&s, "not checked", || checks() > before);
    let m = mr(&s, &alice, n);
    assert_eq!(m["state"], "open", "{m}");
    // On for the third one, it does.
    let third = m["head_oid"].as_str().unwrap().to_owned();
    let r = auto(
        &s,
        &bob,
        n,
        Some(json!({"strategy": "merge-commit", "expected_head_oid": third})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["state"], "merged", "{}", r.body);
    let merged = git.ok(&s.repo_path(&DEMO), &["rev-parse", "main^2"]);
    assert_eq!(merged.trim(), third);
}

#[test]
fn conf_review_38_the_setters_push_moves_it_with_git_and_with_jj() {
    let s = TestServer::start();
    let (git, d) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (w, j, url) = (d.path().join("w"), d.path().join("j"), s.url(&DEMO));
    let (alice, bob) = protected(&s, &git, &w);
    let jj = jj_binaries()
        .last()
        .map(|(version, bin)| Jj::new(version, bin));
    if let Some(jj) = &jj {
        jj.ok(d.path(), &["git", "clone", &url, j.to_str().unwrap()]);
    }
    for branch in ["git", "jj"] {
        // Pushes the change with `text` in it: a new one, or a new version.
        let push = |text: &str, is_new: bool| match (branch, &jj) {
            ("jj", Some(jj)) => {
                if is_new {
                    jj.ok(&j, &["new", "main@origin", "-m", "Add jj"]);
                }
                std::fs::write(j.join("jj.txt"), text).unwrap();
                if is_new {
                    jj.ok(&j, &["bookmark", "create", branch, "-r", "@"]);
                }
                jj.ok(&j, &["git", "push", "--bookmark", branch]);
            }
            _ => {
                if is_new {
                    git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
                    commit(&git, &w, "git.txt");
                }
                std::fs::write(w.join("git.txt"), text).unwrap();
                git.ok(&w, &["commit", "-qa", "--amend", "--no-edit"]);
                git.ok(&w, &["push", "-q", "--force", &url, branch]);
            }
        };
        if branch == "jj" && jj.is_none() {
            continue;
        }
        push("one\n", true);
        let (n, head) = open(&s, &alice, branch, "main");
        let body = json!({"strategy": "merge-commit", "expected_head_oid": head});
        assert_eq!(auto(&s, &alice, n, Some(body)).status, 200);
        push("two\n", false);
        let mut m = Value::Null;
        eventually(&s, "no second revision", || {
            m = mr(&s, &alice, n);
            m["revisions"] == 2
        });
        assert_ne!(m["head_oid"], head);
        assert_eq!(m["auto_merge"]["head_oid"], m["head_oid"], "{branch}: {m}");
        approve(&s, &bob, n);
        eventually(&s, "not merged after the approval", || {
            mr(&s, &alice, n)["state"] == "merged"
        });
        let merged = git.ok(&s.repo_path(&DEMO), &["rev-parse", "main^2"]);
        assert_eq!(merged.trim(), m["head_oid"], "{branch}");
    }
}
