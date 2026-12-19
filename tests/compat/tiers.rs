// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review tiers (REVIEW-20): each change of what would land gets the first
//! tier in the protection's list that matches its own diff, and needs that
//! tier's approvals; the merge request's tier is the most demanding of its
//! changes'. Git-made, jj-made, and mixed stacks get the same tiers.

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::{with_jj_and_mixed, write};
use crate::fork_merge_requests::{api, eventually, token};

const PATHS_TOML: &[u8] =
    b"[migration]\npaths = [\"db/migrations/**\"]\n\n[docs]\npaths = [\"docs/**\"]\n";

/// Opens a merge request for `branch` and waits for its first revision.
pub(crate) fn open(s: &TestServer, token: &str, branch: &str) -> String {
    let r = api(
        s,
        token,
        "POST",
        "/alice/demo/merge-requests",
        Some(json!({"source_branch": branch, "title": branch})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let path = format!("/alice/demo/merge-requests/{}", r.json()["number"]);
    eventually(s, "no first revision", || {
        api(s, token, "GET", &path, None).json()["revisions"] == 1
    });
    path
}

pub(crate) fn writer(s: &TestServer, alice: &str, name: &str) -> String {
    s.create_user(name, slath_tests::server::PASSWORD, false);
    let r = api(
        s,
        alice,
        "PUT",
        &format!("/alice/demo/collaborators/{name}"),
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let mut c = s.login(name, slath_tests::server::PASSWORD);
    slath_tests::http::create_token(&mut c, name, &["repo:write", "mrs:write", "statuses:write"])
}

fn protect(s: &TestServer, alice: &str, pattern: &str, tiers: &Value) -> slath_tests::http::Resp {
    api(
        s,
        alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({"pattern": pattern, "required_approvals": 1, "tiers": tiers})),
    )
}

pub(crate) fn mergeability(s: &TestServer, token: &str, path: &str, upto: Option<&str>) -> Value {
    let q = upto
        .map(|c| format!("?upto_change={c}"))
        .unwrap_or_default();
    api(s, token, "GET", &format!("{path}/mergeability{q}"), None).json()
}

/// The state and reason of the requirement `key`, if listed.
fn req(m: &Value, key: &str) -> Option<(String, String)> {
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

/// A repository whose main defines the classes, and a workspace on it.
fn repo(s: &TestServer, git: &GitClient, d: &std::path::Path) -> (std::path::PathBuf, String) {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README", b"demo\n");
    write(&w, ".slath/paths.toml", PATHS_TOML);
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    (w, url)
}

/// A branch off main with one commit per `(path, contents)`.
pub(crate) fn stack(
    git: &GitClient,
    w: &std::path::Path,
    url: &str,
    branch: &str,
    files: &[(&str, &[u8])],
) {
    git.ok(w, &["switch", "-q", "-C", branch, "main"]);
    for (i, (path, body)) in files.iter().enumerate() {
        write(w, path, body);
        git.ok(w, &["add", "-A"]);
        let msg = if i == 0 { "First" } else { "Second" };
        git.ok(w, &["commit", "-q", "-m", msg]);
    }
    git.ok(w, &["push", "-q", "-f", url, branch]);
}

#[test]
fn conf_review_20_each_change_gets_its_tier_for_every_tool() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let carol = writer(&s, &alice, "carol");
    let dave = writer(&s, &alice, "dave");
    let tiers = json!([
        {"name": "high", "changes": ["migration"], "approvals": 2},
        {"name": "standard"},
        {"name": "docs", "only": ["docs"], "approvals": 0},
    ]);
    let r = protect(&s, &alice, "main", &tiers);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["tiers"], tiers);

    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    stack(
        &git,
        &w,
        &url,
        "git-stack",
        &[
            ("docs/guide.md", b"How to\n"),
            ("db/migrations/0001.sql", b"create table a ();\n"),
        ],
    );
    let mut paths = Vec::new();
    for b in with_jj_and_mixed(d.path(), &url, "git-stack") {
        paths.push(open(&s, &bob, &b));
    }
    for path in &paths {
        let m = mergeability(&s, &alice, path, None);
        let tier = &m["tier"];
        assert_eq!(tier["name"], "high", "{path}: {m}");
        assert_eq!(
            tier["reasons"],
            json!([{"condition": "changes", "value": "migration"}]),
            "{path}"
        );
        let changes = tier["changes"].as_array().unwrap();
        let names: Vec<&str> = changes
            .iter()
            .map(|c| c["tier"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["docs", "high"], "{path}");
        let first = changes[0]["change"].as_str().unwrap().to_owned();
        let second = changes[1]["change"].as_str().unwrap().to_owned();
        assert_eq!(
            req(&m, "tier").unwrap(),
            (
                "met".to_owned(),
                format!(
                    "Review tier: high, as {second} changes migration; the other changes: docs."
                )
            ),
            "{path}"
        );
        // The docs change needs nobody, the migration two people.
        assert_eq!(
            req(&m, "approvals").unwrap(),
            (
                "unmet".to_owned(),
                format!("1 of 2 changes have the required approvals; missing: {second} (0 of 2).")
            ),
            "{path}"
        );
        assert_eq!(m["review"], "none");
        // Landing only the docs change: its own tier, and nothing to wait for.
        let docs = mergeability(&s, &alice, path, Some(&first));
        assert_eq!(docs["tier"]["name"], "docs", "{path}");
        assert_eq!(req(&docs, "approvals").unwrap().0, "met", "{path}");

        for t in [&carol, &dave] {
            let r = api(
                &s,
                t,
                "POST",
                &format!("{path}/reviews"),
                Some(json!({"verdict": "approve"})),
            );
            assert!(r.status < 300, "{}", r.body);
        }
        let m = mergeability(&s, &alice, path, None);
        assert_eq!(req(&m, "approvals").unwrap().0, "met", "{path}: {m}");
        assert_eq!(m["review"], "independent");
    }

    // The merge records its tier and the review it had.
    let head = api(&s, &alice, "GET", &paths[0], None).json()["head_oid"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = api(
        &s,
        &alice,
        "POST",
        &format!("{}/merge", paths[0]),
        Some(json!({"strategy": "merge-commit", "expected_head_oid": head})),
    );
    assert!(r.status < 300, "{}", r.body);
    let ledger = api(&s, &alice, "GET", &format!("{}/ledger", paths[0]), None).json();
    let review = ledger
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "review")
        .unwrap_or_else(|| panic!("{ledger}"));
    assert_eq!(review["detail"]["tier"], "high");
    assert_eq!(review["detail"]["review"], "independent");
}

#[test]
fn conf_review_20_without_tiers_nothing_changes() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    stack(
        &git,
        &w,
        &url,
        "topic",
        &[("db/migrations/0001.sql", b"x\n")],
    );
    let path = open(&s, &bob, "topic");
    let r = api(
        &s,
        &alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({"pattern": "main", "required_approvals": 1})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["tiers"], json!([]));
    let m = mergeability(&s, &alice, &path, None);
    assert_eq!(m["tier"], Value::Null);
    assert_eq!(req(&m, "tier"), None);
    assert_eq!(
        req(&m, "approvals").unwrap(),
        ("unmet".to_owned(), "0 of 1 required approvals.".to_owned())
    );
}

#[test]
fn conf_review_20_tiers_without_people_never_cover_sensitive_paths() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "docs", "only": ["docs"], "approvals": 0}]),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    stack(&git, &w, &url, "guide", &[("docs/guide.md", b"How to\n")]);
    let guide = open(&s, &bob, "guide");

    // The tier is the opt-in: docs merge without anyone's review.
    let m = mergeability(&s, &alice, &guide, None);
    assert_eq!(m["tier"]["name"], "docs");
    assert_eq!(
        req(&m, "tier").unwrap().1,
        "Review tier: docs, as it changes only docs."
    );
    assert!(m["mergeable"].as_bool().unwrap(), "{m}");
    assert_eq!(m["review"], "none");
    // The readiness card keeps the tier's row, with the ladder of tiers
    // from the most demanding and the applied one filled.
    let page = s
        .login("alice", slath_tests::server::PASSWORD)
        .get(&guide)
        .body;
    let (_, row) = page
        .split_once(r#"<span class="requirement-tier">"#)
        .unwrap_or_else(|| panic!("no tier row: {page}"));
    let row = row.split_once("</li>").unwrap().0;
    assert!(
        row.contains("Review tier: docs, as it changes only docs."),
        "{row}"
    );
    assert!(
        row.contains(
            r#"<span class="role-step">standard</span><span class="role-step is-on">docs</span>"#
        ),
        "{row}"
    );

    // Agent instructions are sensitive: never without a person.
    stack(
        &git,
        &w,
        &url,
        "agents",
        &[("docs/AGENTS.md", b"Be brief.\n")],
    );
    let agents = open(&s, &bob, "agents");
    let m = mergeability(&s, &alice, &agents, None);
    assert_eq!(m["tier"]["name"], "standard");
    assert_eq!(
        req(&m, "tier").unwrap().1,
        "Review tier: standard; docs would apply, but it changes sensitive paths."
    );
    assert!(!m["mergeable"].as_bool().unwrap());
}

#[test]
fn conf_review_20_a_reported_status_raises_a_tier_and_never_lowers_one() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let carol = writer(&s, &alice, "carol");
    // Below standard, a reported status would lower: refused.
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "standard"}, {"name": "quiet", "reported": ["risk"], "approvals": 0}]),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("tiers"), "{}", r.body);
    // Fewer approvals above than standard's: refused.
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "risky", "reported": ["risk"], "approvals": 0}, {"name": "standard"}]),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "risky", "reported": ["risk"], "approvals": 2,
                 "checks": [{"context": "security", "reporters": ["carol"]}]}]),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["tiers"][0]["checks"][0]["reporters"],
        json!(["carol"])
    );

    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    stack(&git, &w, &url, "topic", &[("src/lib.rs", b"fn a() {}\n")]);
    let path = open(&s, &bob, "topic");
    let head = api(&s, &alice, "GET", &path, None).json()["head_oid"]
        .as_str()
        .unwrap()
        .to_owned();
    let report = |t: &str, state: &str| {
        let r = api(
            &s,
            t,
            "POST",
            &format!("/alice/demo/statuses/{head}"),
            Some(json!({"state": state, "context": "risk"})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
    };
    assert_eq!(
        mergeability(&s, &alice, &path, None)["tier"]["name"],
        "standard"
    );
    // The author's own report never counts.
    report(&bob, "failure");
    assert_eq!(
        mergeability(&s, &alice, &path, None)["tier"]["name"],
        "standard"
    );
    report(&carol, "failure");
    let m = mergeability(&s, &alice, &path, None);
    assert_eq!(m["tier"]["name"], "risky", "{m}");
    assert_eq!(
        req(&m, "tier").unwrap().1,
        "Review tier: risky, as it has a failing risk status."
    );
    // The tier's check is required, from its reporter.
    assert!(
        m["requirements"].as_array().unwrap().iter().any(
            |r| r["key"] == "statuses" && r["reason"].as_str().unwrap().starts_with("security")
        ),
        "{m}"
    );
    report(&carol, "success");
    assert_eq!(
        mergeability(&s, &alice, &path, None)["tier"]["name"],
        "standard"
    );
}

#[test]
fn conf_review_20_tiers_fail_closed() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    stack(&git, &w, &url, "topic", &[("src/lib.rs", b"fn a() {}\n")]);
    let path = open(&s, &bob, "topic");
    // A class the default branch doesn't define.
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "high", "changes": ["auth"], "approvals": 2}]),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let m = mergeability(&s, &alice, &path, None);
    assert_eq!(
        req(&m, "tier").unwrap(),
        (
            "unmet".to_owned(),
            "Tier high names path class auth, which isn't defined on the default branch."
                .to_owned()
        )
    );
    // Two rules with tiers aren't combined.
    let r = protect(
        &s,
        &alice,
        "main",
        &json!([{"name": "high", "changes": ["migration"], "approvals": 2}]),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = protect(
        &s,
        &alice,
        "ma*",
        &json!([{"name": "big", "lines_over": 100, "approvals": 2}]),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let m = mergeability(&s, &alice, &path, None);
    assert_eq!(
        req(&m, "tier").unwrap(),
        (
            "unmet".to_owned(),
            "Several protection rules for main define tiers: ma*, main.".to_owned()
        )
    );
    // Bots can't save a tier that needs no approvals, even as admins; a
    // tier that needs approvals they may.
    let bot = crate::one_maintainer::admin_bot(&s, &alice);
    let rule = |tiers: Value| {
        api(
            &s,
            &bot,
            "POST",
            "/alice/demo/protections",
            Some(json!({"pattern": "bots/*", "required_approvals": 1, "tiers": tiers})),
        )
    };
    let r = rule(json!([{"name": "docs", "only": ["docs"], "approvals": 0}]));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        r.body
            .contains("Bots can't save tiers that need no approvals"),
        "{}",
        r.body
    );
    let r = rule(json!([{"name": "high", "by": ["bot"], "approvals": 2}]));
    assert_eq!(r.status, 200, "{}", r.body);
}
