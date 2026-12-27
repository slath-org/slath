// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Path classes (REVIEW-15): classes come only from `.slath/paths.toml` on
//! the default branch and from the built-in set, they're facts per change
//! version that Git-made, jj-made, and mixed stacks share, and invalid
//! entries are reported rather than ignored.

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::{with_jj_and_mixed, write};
use crate::fork_merge_requests::{api, eventually, token};

const PATHS_TOML: &str = r#"
[migration]
paths = ["db/migrations/**"]

[tests]
paths = ["checks/**"]

[ci]
paths = ["build/pipeline.yml"]

[Deploy]
paths = ["deploy/**"]

[docs]
paths = ["/docs"]
"#;

/// Opens a merge request for `branch` and waits for its first revision.
fn open(s: &TestServer, token: &str, branch: &str) -> String {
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

fn names(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|c| c["class"].as_str().unwrap())
        .collect()
}

#[test]
fn conf_review_15_classes_come_from_the_default_branch_for_every_tool() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);

    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, ".slath/paths.toml", PATHS_TOML.as_bytes());
    write(&w, "db/migrations/0001.sql", b"create table a ();\n");
    write(&w, "checks/smoke.sh", b"true\n");
    write(&w, "tests/a_test.rs", b"#[test]\nfn t() {}\n");
    write(&w, "src/auth/token.rs", b"fn t() {}\n");
    write(&w, "Dockerfile", b"FROM scratch\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);

    git.ok(&w, &["switch", "-q", "-c", "git-stack"]);
    // First: a migration, and a deleted test of each kind.
    write(&w, "db/migrations/0002.sql", b"create table b ();\n");
    git.ok(&w, &["rm", "-q", "checks/smoke.sh", "tests/a_test.rs"]);
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "First"]);
    // Second: the file defines a class for docs, and docs change. The
    // merge request is still read with the default branch's classes.
    write(
        &w,
        ".slath/paths.toml",
        format!("{PATHS_TOML}\n[handbook]\npaths = [\"handbook/**\"]\n").as_bytes(),
    );
    write(&w, "handbook/a.md", b"# A\n");
    write(&w, "Dockerfile", b"FROM alpine\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Second"]);
    git.ok(&w, &["push", "-q", &url, "git-stack"]);

    let whole = json!([
        {"class": "containers", "paths": ["Dockerfile"]},
        {"class": "migration", "paths": ["db/migrations/0002.sql"]},
        {"class": "tests", "paths": ["checks/smoke.sh"]},
    ]);
    for branch in with_jj_and_mixed(d.path(), &url, "git-stack") {
        let path = open(&s, &alice, &branch);
        let f = api(&s, &alice, "GET", &format!("{path}/facts"), None).json();
        assert_eq!(f["classes"], whole, "{branch}: {f}");
        // The repository's `tests` class replaces the built-in guess.
        assert_eq!(f["deleted_tests"], json!(["checks/smoke.sh"]), "{branch}");
        // `.slath/paths.toml` is sensitive itself.
        assert_eq!(f["sensitive_paths"], json!([".slath/paths.toml"]));
        let mb = api(&s, &alice, "GET", &format!("{path}/mergeability"), None).json();
        assert_eq!(mb["facts"]["classes"], whole, "{branch}");

        let stack = api(&s, &alice, "GET", &format!("{path}/stack"), None).json();
        let commits: Vec<&str> = stack["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["commit_oid"].as_str().unwrap())
            .collect();
        let of = |c: &str| api(&s, &alice, "GET", &format!("{path}/facts?commit={c}"), None).json();
        assert_eq!(
            names(&of(commits[0])["classes"]),
            ["migration", "tests"],
            "{branch}"
        );
        assert_eq!(
            names(&of(commits[1])["classes"]),
            ["containers"],
            "{branch}"
        );
    }

    // The validation view: what's in effect, the errors, and proposals.
    let v = api(&s, &alice, "GET", "/alice/demo/path-classes", None);
    assert_eq!(v.status, 200, "{}", v.body);
    let v = v.json();
    assert_eq!(v["has_file"], true);
    assert_eq!(v["files_cut"], false);
    let classes: Vec<(&str, bool, u64)> = v["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap(),
                c["built_in"].as_bool().unwrap(),
                c["files"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        classes,
        [
            ("agent-config", true, 0),
            ("ci", true, 0),
            ("containers", true, 1),
            ("dependencies", true, 0),
            ("instructions", true, 0),
            ("migration", false, 1),
            ("owners", true, 0),
            ("tests", false, 1),
        ]
    );
    let ci = &v["classes"][1];
    assert_eq!(ci["file_globs"], json!(["build/pipeline.yml"]));
    assert_eq!(
        v["errors"],
        json!([
            {"class": "Deploy", "message": "The class name must start with a lowercase letter."},
            {"class": "docs", "message": "The path \"/docs\" must not start or end with /."},
        ])
    );
    assert_eq!(
        v["proposals"],
        json!([{"name": "auth", "globs": ["src/auth/**"]}])
    );

    // Readers only.
    let anon = s
        .client()
        .api("GET", "/api/v1/repos/alice/demo/path-classes", None, None);
    assert_eq!(anon.status, 404);
}

#[test]
fn conf_review_15_an_unreadable_file_leaves_the_built_in_classes() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    // An empty repository has the built-in classes and nothing else.
    let v = api(&s, &alice, "GET", "/alice/demo/path-classes", None).json();
    assert_eq!(v["has_file"], false);
    assert_eq!(v["classes"].as_array().unwrap().len(), 6, "{v}");

    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    write(w, ".slath/paths.toml", b"[migration\npaths = 1\n");
    write(w, "db/migrations/0001.sql", b"x\n");
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "init"]);
    git.ok(w, &["push", "-q", &s.url(&DEMO), "main"]);
    let v = api(&s, &alice, "GET", "/alice/demo/path-classes", None).json();
    assert_eq!(v["classes"].as_array().unwrap().len(), 6, "{v}");
    let errors = v["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{v}");
    assert_eq!(errors[0]["class"], Value::Null);
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("The file isn't valid TOML; only the built-in classes apply"),
        "{v}"
    );
    // A class the file can't define is still proposed from the tree.
    assert_eq!(v["proposals"][0]["name"], "migration", "{v}");

    // The settings page shows the error and the proposal to paste.
    let mut ui = s.login("alice", slath_tests::server::PASSWORD);
    let page = ui.get("/alice/demo/settings/path-classes");
    assert_eq!(page.status, 200);
    let body = &page.body;
    assert!(
        body.contains("valid TOML; only the built-in classes apply"),
        "{body}"
    );
    assert!(
        body.contains("<pre><code>[migration]\npaths = [\n"),
        "{body}"
    );
    assert!(body.contains("&#34;db/migrations/**&#34;,"), "{body}");
    // Only those who can open settings; readers use the API.
    s.create_user("bob", slath_tests::server::PASSWORD, false);
    let mut bob = s.login("bob", slath_tests::server::PASSWORD);
    assert_eq!(bob.get("/alice/demo/settings/path-classes").status, 404);
}

/// The state and reason of each `path_classes` requirement.
fn class_reqs(s: &TestServer, token: &str, path: &str) -> Vec<(String, String)> {
    let m = api(s, token, "GET", &format!("{path}/mergeability"), None).json();
    m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["key"] == "path_classes")
        .map(|r| {
            (
                r["state"].as_str().unwrap().to_owned(),
                r["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn writer(s: &TestServer, alice: &str, name: &str) -> String {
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
    slath_tests::http::create_token(&mut c, name, &["repo:write", "mrs:write"])
}

#[test]
fn conf_review_15_class_rules_need_their_approvers_for_every_tool() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let carol = writer(&s, &alice, "carol");

    // Names that aren't people are refused; a class that isn't defined yet
    // is accepted.
    let rule = |classes: Value| {
        api(
            &s,
            &alice,
            "POST",
            "/alice/demo/protections",
            Some(json!({"pattern": "main", "required_approvals": 0, "class_rules": classes})),
        )
    };
    let r = rule(json!([{"class": "migration", "approvers": ["nobody-here"]}]));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("class_rules"), "{}", r.body);
    let r = rule(json!([{"class": "Migration", "approvers": ["carol"]}]));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(json!([{"class": "migration", "approvers": []}]));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(json!([{"class": "migration", "approvers": ["carol"]}]));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["class_rules"],
        json!([{"class": "migration", "approvers": ["carol"]}])
    );

    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README", b"demo\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    git.ok(&w, &["switch", "-q", "-c", "git-stack"]);
    write(&w, "db/migrations/0001.sql", b"create table a ();\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "First"]);
    write(&w, "src/lib.rs", b"fn a() {}\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Second"]);
    git.ok(&w, &["push", "-q", &url, "git-stack"]);
    let path = open(&s, &bob, "git-stack");

    // Until the default branch defines the class, nothing can merge.
    let undefined = class_reqs(&s, &alice, &path);
    assert_eq!(
        undefined,
        [(
            "unmet".to_owned(),
            "Path class migration isn't defined on the default branch.".to_owned()
        )]
    );

    // Define it on main; the stacks keep their trees.
    git.ok(&w, &["switch", "-q", "main"]);
    write(
        &w,
        ".slath/paths.toml",
        b"[migration]\npaths = [\"db/migrations/**\"]\n",
    );
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Classes"]);
    git.ok(&w, &["push", "-q", &url, "main"]);

    let mut paths = vec![path];
    for b in with_jj_and_mixed(d.path(), &url, "git-stack")
        .iter()
        .skip(1)
    {
        paths.push(open(&s, &bob, b));
    }
    for path in &paths {
        let needs = (
            "unmet".to_owned(),
            "Changes migration (db/migrations/0001.sql). Needs an approval by carol.".to_owned(),
        );
        assert_eq!(
            class_reqs(&s, &alice, path),
            std::slice::from_ref(&needs),
            "{path}"
        );
        // Someone else's approval doesn't meet it.
        let review = |t: &str| {
            let r = api(
                &s,
                t,
                "POST",
                &format!("{path}/reviews"),
                Some(json!({"verdict": "approve"})),
            );
            assert!(r.status < 300, "{}", r.body);
        };
        review(&alice);
        assert_eq!(class_reqs(&s, &alice, path), [needs], "{path}");
        review(&carol);
        assert_eq!(
            class_reqs(&s, &alice, path),
            [(
                "met".to_owned(),
                "Changes migration; approved by carol.".to_owned()
            )],
            "{path}"
        );
    }
}

#[test]
fn conf_review_15_folding_classes_leave_files_out_of_review() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let r = api(
        &s,
        &alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({"pattern": "main", "required_approvals": 1, "require_viewed_files": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let url = s.url(&DEMO);
    git.ok(w, &["init", "-q", "-b", "main"]);
    // A folding class, which can't fold a sensitive path.
    write(
        w,
        ".slath/paths.toml",
        b"[api-docs]\npaths = [\"docs/api/*.json\", \"AGENTS.md\"]\nfold = true\n",
    );
    write(w, "README", b"demo\n");
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "init"]);
    git.ok(w, &["push", "-q", &url, "main"]);
    git.ok(w, &["switch", "-q", "-c", "topic"]);
    write(w, "docs/api/openapi.json", b"{\"openapi\": \"3.1.0\"}\n");
    write(w, "AGENTS.md", b"Be nice.\n");
    write(w, "src/lib.rs", b"fn a() {}\n");
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Topic"]);
    git.ok(w, &["push", "-q", &url, "topic"]);
    let path = open(&s, &alice, "topic");

    // The inventory names the rule.
    let inv = api(&s, &alice, "GET", &format!("{path}/inventory"), None).json();
    let class: Vec<(&str, &str, &str)> = inv["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap(),
                f["class"].as_str().unwrap(),
                f["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        class,
        [
            ("AGENTS.md", "content", "changed"),
            ("docs/api/openapi.json", "by_rule", "in path class api-docs"),
            ("src/lib.rs", "content", "changed"),
        ]
    );

    // Coverage leaves the folded file out; viewing the others is enough.
    let mut ui = s.login("bob", slath_tests::server::PASSWORD);
    let n = path.rsplit('/').next().unwrap();
    let page = format!("/alice/demo/merge-requests/{n}/files");
    for p in ["AGENTS.md", "src/lib.rs"] {
        let r = slath_tests::http::submit(
            &mut ui,
            &page,
            &format!("/alice/demo/merge-requests/{n}/viewed"),
            &[("path", p), ("viewed", "true"), ("back", &page)],
        );
        assert_eq!(r.status, 303, "{}", r.body);
    }
    let r = api(
        &s,
        &bob,
        "POST",
        &format!("{path}/reviews"),
        Some(json!({"verdict": "approve"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let mb = api(&s, &alice, "GET", &format!("{path}/mergeability"), None).json();
    assert_eq!(mb["coverage"]["unviewed_files"], json!([]), "{mb}");
    assert_eq!(
        mb["coverage"]["excluded_by_rule"],
        json!([{"path": "docs/api/openapi.json", "class": "api-docs"}])
    );
    let viewed = mb["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "viewed_files")
        .unwrap();
    assert_eq!(viewed["state"], "met", "{mb}");

    // The diff page folds it with the reason.
    let html = ui.get(&page);
    assert!(
        html.body.contains("Folded: in path class api-docs."),
        "{}",
        html.body
    );
}

/// Classes with and without descriptions, one too long and one with a
/// hidden character.
fn described_paths_toml() -> String {
    format!(
        r#"
[migration]
paths = ["db/migrations/**"]
description = "Drop columns in two releases."

[api]
paths = ["api/**"]
description = "Keep old fields for a release.{zwsp}"

[web]
paths = ["web/**"]
description = "{long}"

[docs]
paths = ["docs/**"]
"#,
        zwsp = '\u{200b}',
        long = "x".repeat(1025),
    )
}

#[test]
fn conf_review_15_descriptions_go_where_their_classes_do() {
    use crate::work_orders::{World, bot, wait_revisions};
    let w = World::start();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("w");
    std::fs::create_dir_all(&p).unwrap();
    let url = w.s.url(&DEMO);
    git.ok(&p, &["init", "-q", "-b", "main"]);
    write(&p, ".slath/paths.toml", described_paths_toml().as_bytes());
    for f in [
        "db/migrations/0001.sql",
        "api/a.json",
        "web/a.ts",
        "docs/a.md",
    ] {
        write(&p, f, b"a\n");
    }
    git.ok(&p, &["add", "-A"]);
    git.ok(&p, &["commit", "-q", "-m", "init"]);
    git.ok(&p, &["push", "-q", &url, "main"]);
    let main = git.ok(&p, &["rev-parse", "HEAD"]).trim().to_owned();
    // A release branch whose own file says something else: descriptions
    // come from the default branch whatever the target.
    git.ok(&p, &["switch", "-q", "-c", "release"]);
    write(
        &p,
        ".slath/paths.toml",
        b"[migration]\npaths = [\"db/migrations/**\"]\ndescription = \"Release text.\"\n",
    );
    git.ok(&p, &["commit", "-q", "-am", "Release"]);
    git.ok(&p, &["push", "-q", &url, "release"]);
    git.ok(&p, &["switch", "-q", "-c", "git-stack", "main"]);
    write(&p, "db/migrations/0002.sql", b"b\n");
    git.ok(&p, &["add", "-A"]);
    git.ok(&p, &["commit", "-q", "-m", "First"]);
    write(&p, "docs/b.md", b"b\n");
    write(&p, "web/b.ts", b"b\n");
    git.ok(&p, &["add", "-A"]);
    git.ok(&p, &["commit", "-q", "-m", "Second"]);
    git.ok(&p, &["push", "-q", &url, "git-stack"]);

    let get = |token: &str, path: &str| {
        let r = w.api(token, "GET", path, None);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.json()
    };
    let migration = json!({"commit": main, "classes": [
        {"name": "migration", "description": "Drop columns in two releases."}]});

    // The validation view: each description with its class; the long one
    // is an error and its class still applies.
    let v = get(&w.alice, "/path-classes");
    let class = |n: &str| {
        v["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(
        class("migration")["description"],
        "Drop columns in two releases."
    );
    assert_eq!(class("docs")["description"], Value::Null);
    assert_eq!(class("web")["description"], Value::Null);
    assert_eq!(class("web")["files"], 1);
    assert_eq!(
        v["errors"],
        json!([{"class": "web",
                "message": "The description is longer than 1 KiB; the class applies without it."}])
    );

    // A merge request gets the descriptions of the classes it changes,
    // into main or another branch, whichever tool made it.
    let mut n = 0;
    for branch in with_jj_and_mixed(d.path(), &url, "git-stack") {
        for target in ["main", "release"] {
            let r = w.api(
                &w.bob,
                "POST",
                "/merge-requests",
                Some(json!({"source_branch": branch, "target_branch": target,
                            "title": branch})),
            );
            assert_eq!(r.status, 201, "{}", r.body);
            n = r.json()["number"].as_i64().unwrap();
            wait_revisions(&w, n, 1);
            let i = get(&w.bob, &format!("/merge-requests/{n}/instructions"));
            assert_eq!(i["path_classes"], migration, "{branch} into {target}");
            let it = get(&w.bob, &format!("/merge-requests/{n}/iteration"));
            assert_eq!(it["instructions"]["path_classes"], migration);
            let f = get(&w.bob, &format!("/merge-requests/{n}/facts"));
            assert_eq!(names(&f["classes"]), ["docs", "migration", "web"]);
            assert_eq!(f["classes"][1].get("description"), None);
        }
    }

    // The Facts panel shows it with its class, as the repository's text;
    // the settings page with its class.
    let mut ui = w.s.login("alice", slath_tests::server::PASSWORD);
    let page = ui.get(&format!("/alice/demo/merge-requests/{n}"));
    assert_eq!(page.status, 200);
    assert_eq!(
        page.body
            .matches("From <code>.slath/paths.toml</code>: <q><bdi>Drop columns in two releases.</bdi></q>")
            .count(),
        1,
        "{}",
        page.body
    );
    assert!(!page.body.contains("Release text."));
    let page = ui.get("/alice/demo/settings/path-classes");
    assert!(
        page.body
            .contains("<bdi>Drop columns in two releases.</bdi>")
    );
    assert!(!page.body.contains(&"x".repeat(1025)));

    // An order's task token gets the classes its scope may touch, with
    // the hidden-character marker; people get every described class.
    let all = get(&w.alice, "/instructions");
    assert_eq!(names_of(&all["path_classes"]), ["api", "migration"]);
    let claimer = bot(&w.s, "alice", "claimer", "work_orders:claim");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/claimer",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = w.api(
        &w.alice,
        "POST",
        "/work-orders",
        Some(
            json!({"target": {"issue": 1}, "bot": "claimer", "goal": "API",
                    "scope": ["api/**", "README"]}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.api(&claimer, "POST", "/work-orders/1/claim", None);
    assert_eq!(r.status, 201, "{}", r.body);
    let task = r.json()["token"].as_str().unwrap().to_owned();
    let api_only = json!({"commit": main, "classes": [
        {"name": "api", "description": "Keep old fields for a release.\u{200b}",
         "hidden_characters": true}]});
    assert_eq!(get(&task, "/instructions")["path_classes"], api_only);
    let state = get(&task, "/work-orders/1/state");
    let delivered: Vec<&Value> = state["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "instructions")
        .collect();
    assert_eq!(delivered.len(), 1, "{state}");
    assert_eq!(delivered[0]["value"]["path_classes"], api_only);
}

fn names_of(v: &Value) -> Vec<&str> {
    v["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect()
}
