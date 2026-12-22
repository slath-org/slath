// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The accountable person's review of a bot's work (REVIEW-32): offered
//! only for versions a bot made, never an approval, counted only while
//! the reviewed patch stays, and asked for by review tiers.

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::one_maintainer::{api, mergeability, token};

/// A bot of alice's that writes to alice/demo; its token.
fn agent(s: &TestServer, alice: &str) -> String {
    let (ok, out, err) = s.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "alice",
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
    let r = api(
        s,
        alice,
        "PUT",
        "/collaborators/agent",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    serde_json::from_str::<Value>(&out).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn requirement(m: &Value, key: &str) -> Option<(String, String)> {
    m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == key)
        .map(|r| {
            (
                r["state"].as_str().unwrap().to_owned(),
                r["reason"].as_str().unwrap().to_owned(),
            )
        })
}

fn review(s: &TestServer, t: &str, n: i64, verdict: &str) -> slath_tests::http::Resp {
    api(
        s,
        t,
        "POST",
        &format!("/merge-requests/{n}/reviews"),
        Some(json!({"verdict": verdict})),
    )
}

/// The URL of alice/demo with `user`'s token.
fn url_as(s: &TestServer, user: &str, token: &str) -> String {
    let url = s.url(&DEMO);
    let (scheme, rest) = url.split_once("://").unwrap();
    format!(
        "{scheme}://{user}:{token}@{}",
        rest.split_once('@').unwrap().1
    )
}

#[test]
fn conf_review_32_the_accountable_person_reviews_a_bots_work() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    s.create_user("bob", PASSWORD, false);
    let r = api(
        &s,
        &alice,
        "PUT",
        "/collaborators/bob",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let bob = token(&s, "bob");
    let bot = agent(&s, &alice);
    let r = api(
        &s,
        &alice,
        "POST",
        "/protections",
        Some(
            json!({"pattern": "main", "required_approvals": 1, "block_force_push": false,
                    "tiers": [{"name": "bot-work", "by": ["bot"], "approvals": 0,
                               "accountable_review": true}]}),
        ),
    );
    assert_eq!(r.status, 200, "{}", r.body);

    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    git.ok(&w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README"), "demo\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "main"]);
    // alice's own merge request: nothing a bot made, nothing to offer.
    git.ok(&w, &["switch", "-q", "-c", "mine"]);
    std::fs::write(w.join("mine.txt"), "mine\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Mine"]);
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "mine"]);
    let r = api(
        &s,
        &alice,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "mine", "title": "Mine"})),
    );
    let own = r.json()["number"].as_i64().unwrap();
    mergeability(&s, &alice, own);
    let r = review(&s, &alice, own, "accountable_review");
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("one maintainer"), "{}", r.body);

    // The bot's merge request: alice answers for it as the bot's owner.
    git.ok(&w, &["switch", "-q", "-C", "bot-topic", "main"]);
    std::fs::write(w.join("a.txt"), "by the bot\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Bot change"]);
    git.ok(&w, &["push", "-q", &url_as(&s, "agent", &bot), "bot-topic"]);
    let r = api(
        &s,
        &bot,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "bot-topic", "title": "Bot change"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let m = mergeability(&s, &alice, n);
    assert_eq!(m["tier"]["name"], "bot-work", "{m}");
    assert_eq!(
        requirement(&m, "accountable_review"),
        Some((
            "unmet".to_owned(),
            "Needs alice's review as the accountable person for the bot's changes.".to_owned()
        ))
    );
    // Only the accountable person, never as an approval.
    let r = review(&s, &bob, n, "accountable_review");
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("for changes a bot made"), "{}", r.body);
    assert_eq!(review(&s, &alice, n, "accountable_review").status, 201);
    let m = mergeability(&s, &alice, n);
    assert_eq!(
        requirement(&m, "accountable_review"),
        Some((
            "met".to_owned(),
            "alice reviewed the bot's changes as the accountable person.".to_owned()
        ))
    );
    assert_eq!(m["review"], "accountable", "{m}");
    let reviews = api(
        &s,
        &alice,
        "GET",
        &format!("/merge-requests/{n}/reviews"),
        None,
    )
    .json();
    assert_eq!(reviews[0]["counts"], false, "{reviews}");

    // alice adds a change of her own: it needs an approval, not her review.
    git.ok(&w, &["fetch", "-q", &s.url(&DEMO), "bot-topic"]);
    git.ok(&w, &["reset", "-q", "--hard", "FETCH_HEAD"]);
    std::fs::write(w.join("b.txt"), "by alice\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Alice's change"]);
    git.ok(&w, &["push", "-q", &s.url(&DEMO), "bot-topic"]);
    crate::fork_merge_requests::eventually(&s, "no second revision", || {
        api(&s, &alice, "GET", &format!("/merge-requests/{n}"), None).json()["revisions"] == 2
    });
    let m = mergeability(&s, &alice, n);
    assert_eq!(
        requirement(&m, "accountable_review").unwrap().0,
        "met",
        "{m}"
    );
    let (state, reason) = requirement(&m, "approvals").unwrap();
    assert_eq!(state, "unmet", "{m}");
    assert!(reason.contains("(0 of 1)"), "{reason}");
    assert_eq!(review(&s, &bob, n, "approve").status, 201);
    let m = mergeability(&s, &alice, n);
    assert_eq!(requirement(&m, "approvals").unwrap().0, "met", "{m}");

    // The bot changes its patch: alice's review no longer covers it.
    git.ok(&w, &["switch", "-q", "-C", "bot-topic", "main"]);
    std::fs::write(w.join("a.txt"), "by the bot, again\n").unwrap();
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Bot change"]);
    git.ok(
        &w,
        &["push", "-q", "-f", &url_as(&s, "agent", &bot), "bot-topic"],
    );
    crate::fork_merge_requests::eventually(&s, "no third revision", || {
        api(&s, &alice, "GET", &format!("/merge-requests/{n}"), None).json()["revisions"] == 3
    });
    let m = mergeability(&s, &alice, n);
    assert_eq!(
        requirement(&m, "accountable_review").unwrap().0,
        "unmet",
        "{m}"
    );

    // Whitespace is a change like any other, for her review too.
    assert_eq!(review(&s, &alice, n, "accountable_review").status, 201);
    let m = mergeability(&s, &alice, n);
    assert_eq!(requirement(&m, "accountable_review").unwrap().0, "met");
    std::fs::write(w.join("a.txt"), "by the bot,again\n").unwrap();
    git.ok(&w, &["commit", "-qa", "--amend", "--no-edit"]);
    git.ok(
        &w,
        &["push", "-q", "-f", &url_as(&s, "agent", &bot), "bot-topic"],
    );
    crate::fork_merge_requests::eventually(&s, "no fourth revision", || {
        api(&s, &alice, "GET", &format!("/merge-requests/{n}"), None).json()["revisions"] == 4
    });
    let m = mergeability(&s, &alice, n);
    assert_eq!(
        requirement(&m, "accountable_review").unwrap().0,
        "unmet",
        "{m}"
    );
}

#[test]
fn conf_review_32_hidden_characters_need_every_file_viewed_under_the_policy() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    let n = crate::one_maintainer::open_mr(&s, &alice, &w, "note.txt");
    // The topic's file gets a hidden character.
    let git = GitClient::new();
    std::fs::write(w.join("note.txt"), "read \u{202E}this\n").unwrap();
    git.ok(&w, &["commit", "-q", "-a", "--amend", "--no-edit"]);
    git.ok(&w, &["push", "-q", "-f", &s.url(&DEMO), "topic"]);
    crate::fork_merge_requests::eventually(&s, "no second revision", || {
        api(&s, &alice, "GET", &format!("/merge-requests/{n}"), None).json()["revisions"] == 2
    });
    let r = api(
        &s,
        &alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "main", "required_approvals": 1, "single_maintainer": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(review(&s, &alice, n, "accountable_review").status, 201);
    let (state, reason) = requirement(&mergeability(&s, &alice, n), "approvals").unwrap();
    assert_eq!(state, "unmet");
    assert_eq!(
        reason,
        "Under the one-maintainer policy, alice's review needs every file viewed, as it adds hidden characters: 0 of 1 are."
    );
    let mut ui = s.login("alice", PASSWORD);
    let files = format!("/alice/demo/merge-requests/{n}/files");
    let r = slath_tests::http::submit(
        &mut ui,
        &files,
        &format!("/alice/demo/merge-requests/{n}/viewed"),
        &[("path", "note.txt"), ("viewed", "true"), ("back", &files)],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(review(&s, &alice, n, "accountable_review").status, 201);
    let (state, _) = requirement(&mergeability(&s, &alice, n), "approvals").unwrap();
    assert_eq!(state, "met");
}
