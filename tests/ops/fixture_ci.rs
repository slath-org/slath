// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What 0.5 adds to the release fixture: the repository `acme/pipeline` with
//! a runner, a secret, and a variable; a run that kept a file, and one that
//! failed; a published release; a private report; a blocked account; and a
//! merge request that waits in the merge queue.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::Digest as _;
use slath_tests::ci_runner::{CiRunner, step};
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::{GitClient, PASSWORD, TestServer};

const WORKFLOW: &str = "\
name: Checks
on: {push: {branches: [main]}}
jobs:
  build:
    runs-on: linux
    steps: [{name: Build, run: make}]
  test:
    needs: build
    runs-on: linux
    steps: [{name: Test, run: make test}]
";

const REPO: &str = "repos/acme/pipeline";

/// Expects alice as an owner of acme, and bob.
pub fn write(s: &TestServer, git: &GitClient, work: &Path) {
    let mut alice = s.login("alice", PASSWORD);
    create_repo(&mut alice, "acme", "pipeline", "public");
    let scopes = [
        "repo:write",
        "mrs:write",
        "statuses:write",
        "reports:write",
        "user:write",
    ];
    let token = create_token(&mut alice, "fixture-0.5", &scopes);
    let call_as = |token: &str, method: &str, path: &str, body: Value| {
        let body = (!body.is_null()).then_some(body);
        let path = format!("/api/v1/{path}");
        let r = s.client().api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        if r.body.is_empty() {
            Value::Null
        } else {
            r.json()
        }
    };
    let call = |method: &str, path: &str, body: Value| call_as(&token, method, path, body);

    for (path, value) in [
        ("secrets/DEPLOY_KEY", "a secret"),
        ("variables/PLACE", "here"),
    ] {
        call("PUT", &format!("{REPO}/ci/{path}"), json!({"value": value}));
    }
    let runner = CiRunner::register(s, &token, REPO, "build-1");
    let dir = work.join("pipeline");
    std::fs::create_dir_all(dir.join(".slath/workflows")).unwrap();
    std::fs::write(dir.join(".slath/workflows/checks.yml"), WORKFLOW).unwrap();
    git.ok(&dir, &["init", "-q", "-b", "main"]);
    let url = |token: &str| format!("http://git:{token}@{}/acme/pipeline.git", s.addr);
    let push = |token: &str, file: &str, branch: &str| {
        std::fs::write(dir.join(file), file).unwrap();
        git.ok(&dir, &["add", "-A"]);
        git.ok(&dir, &["commit", "-q", "-m", &format!("Add {file}")]);
        git.ok(&dir, &["push", "-q", &url(token), branch]);
    };
    for (file, outcome) in [("one.txt", "success"), ("two.txt", "failure")] {
        push(&token, file, "main");
        let steps = json!([step(0, 0, 800, "success")]);
        let built = (
            &[(0, "cc app.c")][..],
            &[("app", None, &b"PK an app"[..])][..],
        );
        runner.work("build", built, &steps, Some(true));
        let steps = json!([step(0, 0, 400, outcome)]);
        let tested = (&[(0, "1 test")][..], &[][..]);
        runner.work("test", tested, &steps, Some(outcome == "success"));
    }

    git.ok(&dir, &["tag", "v1.0"]);
    git.ok(&dir, &["push", "-q", &url(&token), "v1.0"]);
    let release = json!({"tag": "v1.0", "title": "1.0", "notes": "The **first** release."});
    let release = call("POST", &format!("{REPO}/releases"), release);
    let release = format!("{REPO}/releases/{}", release["id"].as_str().unwrap());
    let auth = format!("Bearer {token}");
    let r = s.client().request(
        "PUT",
        &format!("/api/v1/{release}/assets/app.txt"),
        &[("authorization", &auth)],
        Some(("application/octet-stream", b"an app".to_vec())),
    );
    assert!(r.status < 300, "{} {}", r.status, r.body);
    let hash = sha2::Sha256::digest(b"an app");
    let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let files = json!({"expected_assets": [{"name": "app.txt", "sha256": hash}]});
    call("POST", &format!("{release}/publish"), files);

    call("PATCH", REPO, json!({"private_reports": true}));
    let report = json!({"title": "The app runs what it reads", "body": "Try a long name."});
    let report = call("POST", &format!("{REPO}/reports"), report);
    let report = format!("{REPO}/reports/{}", report["id"].as_str().unwrap());
    let comment = json!({"body": "Thanks, we can see it, too."});
    call("POST", &format!("{report}/comments"), comment);
    call("PUT", &format!("{report}/people/bob"), Value::Null);
    s.create_user("mallory", PASSWORD, false);
    call("PUT", "orgs/acme/blocks/mallory", Value::Null);

    let rule = json!({"pattern": "main", "required_status_contexts": ["ci"],
        "required_approvals": 0, "merge_queue_minutes": 60});
    call("POST", &format!("{REPO}/protections"), rule);
    // Bob opens it, because nobody can report the checks of their own.
    call(
        "PUT",
        &format!("{REPO}/collaborators/bob"),
        json!({"role": "write"}),
    );
    let mut bob = s.login("bob", PASSWORD);
    let bob = create_token(&mut bob, "fixture-0.5", &["repo:write", "mrs:write"]);
    git.ok(&dir, &["switch", "-q", "-c", "three"]);
    push(&bob, "three.txt", "three");
    let mr = json!({"source_branch": "three", "title": "Add three.txt"});
    let mr = call_as(&bob, "POST", &format!("{REPO}/merge-requests"), mr);
    let mr = format!("{REPO}/merge-requests/{}", mr["number"]);
    let head = until(|| {
        let mr = call("GET", &mr, Value::Null);
        (mr["revisions"] == 1).then(|| mr["head_oid"].as_str().unwrap().to_owned())
    });
    let passed = json!({"state": "success", "context": "ci"});
    call("POST", &format!("{REPO}/statuses/{head}"), passed);
    let add = json!({"strategy": "merge-commit", "expected_head_oid": head});
    call("POST", &format!("{mr}/queue"), add);
    let count = |query: &str| s.db.query_one(query) == "1";
    until(|| count("SELECT count(*)::text FROM merge_queue_candidates").then_some(()));
    until(|| {
        count("SELECT count(*)::text FROM workflow_runs WHERE state = 'failure'").then_some(())
    });
}

fn until<T>(mut is_done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(done) = is_done() {
            return done;
        }
        assert!(start.elapsed().as_secs() < 30, "it took too long");
        std::thread::sleep(Duration::from_millis(100));
    }
}
