// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Owner validation and coverage (REVIEW-25): owner files are checked on
//! the Owners page and where a merge request changes them; unowned
//! folders, stale owners, and suggestions from history are listed; and a
//! `CODEOWNERS` file converts into a merge request with owner files.

use serde_json::{Value, json};
use slath_tests::server::{GitClient, PASSWORD};

use crate::facts::write;
use crate::owners::{APP, Org, org, robo};

/// A workspace with main pushed to acme/app.
fn main_with(o: &Org, files: &[(&str, &[u8])]) -> (tempfile::TempDir, std::path::PathBuf, String) {
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = o.s.url(&APP);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    for (p, b) in files {
        write(&w, p, b);
    }
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    (d, w, url)
}

fn branch(w: &std::path::Path, url: &str, name: &str, files: &[(&str, &[u8])]) {
    let git = GitClient::new();
    git.ok(w, &["switch", "-q", "-C", name, "main"]);
    for (p, b) in files {
        write(w, p, b);
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", name]);
    git.ok(w, &["push", "-q", "-f", url, name]);
}

#[test]
fn conf_review_25_owner_files_are_checked_where_they_are_and_where_they_change() {
    let o = org();
    o.s.create_user("erin", PASSWORD, false);
    let bob = o.token("bob");
    let carol = o.token("carol");
    let _robo = robo(&o);
    let (_d, w, url) = main_with(
        &o,
        &[
            (
                "web/OWNERS.toml",
                b"owners = [\"carol\", \"bobb\", \"erin\", \"robo\", \"acme/dba\"]\n[[files]]\npaths = [\"nothing/**\"]\nowners = [\"carol\"]\n",
            ),
            ("web/a.ts", b"a\n"),
            ("api/x.rs", b"x\n"),
            ("README", b"app\n"),
        ],
    );
    let page = o.api(&o.alice, "GET", "/owners", None).json();
    assert_eq!(
        page["files"],
        json!([{"path": "web/OWNERS.toml",
                "errors": ["\"bobb\" isn't a user or team of the repository's organization.",
                           "robo is a bot; bots' approvals never count for owners."],
                "warnings": ["erin has no write access, so their approval can't count.",
                             "[[files]] 1 (nothing/**) matches no file."]}]),
        "{page}"
    );
    assert_eq!(
        page["unowned"],
        json!([{"folder": "/", "files": 1}, {"folder": "api/", "files": 1}])
    );
    assert_eq!(page["stale"][0]["name"], "erin");
    assert_eq!(page["codeowners"], Value::Null);
    // The settings page shows the same.
    let html =
        o.s.login("alice", PASSWORD)
            .get("/acme/app/settings/owners")
            .body;
    assert!(html.contains("matches no file"), "{html}");
    assert!(html.contains("<code>api/</code>"), "{html}");

    // Suggestions come from approvals on merged changes, and change nothing.
    branch(&w, &url, "api-change", &[("api/y.rs", b"y\n")]);
    let path = o.open(&bob, "api-change");
    o.approve(&carol, &path);
    let head = o.api(&o.alice, "GET", &path, None).json()["head_oid"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = o.api(
        &o.alice,
        "POST",
        &format!("{path}/merge"),
        Some(json!({"expected_head_oid": head})),
    );
    assert!(r.status < 300, "{}", r.body);
    let page = o.api(&o.alice, "GET", "/owners", None).json();
    assert_eq!(
        page["suggestions"],
        json!([{"folder": "api/", "people": [{"name": "carol", "approvals": 1}]}])
    );
    assert_eq!(page["files"].as_array().unwrap().len(), 1);

    // A merge request that changes an owner file: its issues are a fact,
    // and errors block only where owners are required.
    branch(
        &w,
        &url,
        "owners-change",
        &[("web/OWNERS.toml", b"owners = [\"ghost\"]\n")],
    );
    let path = o.open(&bob, "owners-change");
    let facts = o
        .api(&o.alice, "GET", &format!("{path}/facts"), None)
        .json();
    assert_eq!(
        facts["owner_files"],
        json!([{"path": "web/OWNERS.toml", "level": "error",
                "message": "\"ghost\" isn't a user or team of the repository's organization."}])
    );
    let has_req = |m: &Value| {
        m["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["key"] == "owner_files")
    };
    assert!(!has_req(&o.mergeability(&path)));
    let r = o.api(
        &o.alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "main", "required_approvals": 0, "require_owners": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let m = o.mergeability(&path);
    let req = m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "owner_files")
        .cloned()
        .unwrap();
    assert_eq!(req["state"], "unmet");
    assert_eq!(
        req["reason"],
        "web/OWNERS.toml would have errors: \"ghost\" isn't a user or team of the repository's organization."
    );
}

#[test]
fn conf_review_25_codeowners_convert_into_a_merge_request() {
    let o = org();
    let bob = o.token("bob");
    let bot = robo(&o);
    // Nothing to convert yet.
    let (_d, w, url) = main_with(&o, &[("README", b"app\n")]);
    let r = o.api(&o.alice, "POST", "/owners/from-codeowners", None);
    assert_eq!(r.status, 404, "{}", r.body);
    let git = GitClient::new();
    git.ok(&w, &["switch", "-q", "main"]);
    write(
        &w,
        ".github/CODEOWNERS",
        b"*  @dave\n*.sql @acme/dba\n/docs/ @carol x@example.org\n/legacy/ @gone\n",
    );
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "codeowners"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    let main_before = git.ok(&w, &["rev-parse", "HEAD"]);
    assert_eq!(
        o.api(&o.alice, "GET", "/owners", None).json()["codeowners"],
        ".github/CODEOWNERS"
    );
    // Bots can't start it.
    assert_eq!(
        o.api(&bot, "POST", "/owners/from-codeowners", None).status,
        403
    );
    let r = o.api(&bob, "POST", "/owners/from-codeowners", None);
    assert_eq!(r.status, 201, "{}", r.body);
    let m = r.json();
    assert_eq!(m["source_branch"], "slath/owners-from-codeowners");
    assert_eq!(m["author"], "bob");
    let report = m["description"].as_str().unwrap();
    assert!(
        report.contains("Line 3: x@example.org is an email address"),
        "{report}"
    );
    assert!(
        report.contains("Line 4: gone isn't a user or team"),
        "{report}"
    );
    assert!(
        report.contains("Line 4: /legacy/ has no owner left"),
        "{report}"
    );
    // Nothing else is written: main stays, the branch adds OWNERS.toml only.
    git.ok(&w, &["fetch", "-q", &url, "main"]);
    let fetched_main = git.ok(&w, &["rev-parse", "FETCH_HEAD"]);
    assert_eq!(fetched_main.trim(), main_before.trim());
    git.ok(&w, &["fetch", "-q", &url, "slath/owners-from-codeowners"]);
    let changed = git.ok(&w, &["diff", "--name-only", "main", "FETCH_HEAD"]);
    assert_eq!(changed.trim(), "OWNERS.toml");
    // The proposal's owner files ask for GitHub's owners.
    let toml = git.ok(&w, &["show", "FETCH_HEAD:OWNERS.toml"]);
    assert!(
        toml.contains("paths = [\"**/*.sql\"]\nowners = [\"acme/dba\"]"),
        "{toml}"
    );
    assert!(
        toml.find("**/*.sql").unwrap() < toml.find("paths = [\"**\"]").unwrap(),
        "{toml}"
    );
}
