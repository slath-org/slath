// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Conditional required checks (REVIEW-28): a required context limited to
//! projects, path classes, or globs is required exactly when what would
//! land touches them, as the default branch defines them; otherwise the
//! merge box says why it isn't. Git-made, jj-made, and mixed stacks get
//! the same answers.

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, TestServer};

use crate::facts::{with_jj_and_mixed, write};
use crate::fork_merge_requests::{api, token};
use crate::tiers::{mergeability, open, writer};

const PROJECTS_TOML: &[u8] =
    b"detect = []\n\n[web]\nroot = \"apps/web\"\n\n[api]\nroot = \"apps/api\"\n";
const PATHS_TOML: &[u8] = b"[migration]\npaths = [\"db/migrations/**\"]\n\n[broken]\npaths = 3\n";

/// The rule of the fixture: `ci/web` for the web project, `ci/docs` for
/// docs, `ci/db` for the migration class, `ci/all` always.
fn protect(s: &TestServer, alice: &str) {
    let r = api(
        s,
        alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({
            "pattern": "main",
            "required_approvals": 0,
            "required_status_contexts": ["ci/all", "ci/db", "ci/docs", "ci/web"],
            "status_applies_to": {
                "ci/web": {"projects": ["web"]},
                "ci/docs": {"paths": ["docs/**"]},
                "ci/db": {"classes": ["migration"]},
            },
        })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["status_applies_to"],
        json!({
            "ci/web": {"projects": ["web"], "classes": [], "paths": []},
            "ci/docs": {"projects": [], "classes": [], "paths": ["docs/**"]},
            "ci/db": {"projects": [], "classes": ["migration"], "paths": []},
        })
    );
}

/// A repository whose main defines the projects and classes, and a
/// workspace on it.
fn repo(s: &TestServer, git: &GitClient, d: &std::path::Path) -> (std::path::PathBuf, String) {
    let w = d.join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = s.url(&DEMO);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "README", b"demo\n");
    write(&w, ".slath/projects.toml", PROJECTS_TOML);
    write(&w, ".slath/paths.toml", PATHS_TOML);
    write(&w, "apps/web/index.ts", b"export {};\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    (w, url)
}

/// One commit's files: `(path, contents)`, `None` deleting the file.
type Commit<'a> = &'a [(&'a str, Option<&'a [u8]>)];

/// A branch off main with one commit per list of `(path, contents)`;
/// `None` deletes the file.
fn branch(git: &GitClient, w: &std::path::Path, url: &str, name: &str, commits: &[Commit<'_>]) {
    git.ok(w, &["switch", "-q", "-C", name, "main"]);
    for (i, files) in commits.iter().enumerate() {
        for (path, body) in *files {
            match body {
                Some(b) => write(w, path, b),
                None => std::fs::remove_file(w.join(path)).unwrap(),
            }
        }
        git.ok(w, &["add", "-A"]);
        let msg = if i == 0 { "First" } else { "Second" };
        git.ok(w, &["commit", "-q", "-m", msg]);
    }
    git.ok(w, &["push", "-q", "-f", url, name]);
}

/// The `statuses` rows: (state, reason), sorted by reason.
fn checks(m: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["key"] == "statuses")
        .map(|r| {
            (
                r["state"].as_str().unwrap().to_owned(),
                r["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn waiting(ctx: &str) -> (String, String) {
    ("pending".to_owned(), format!("{ctx}: no status yet."))
}

fn not_required(ctx: &str, what: &str) -> (String, String) {
    (
        "met".to_owned(),
        format!("{ctx}: not required, as nothing in {what} changed."),
    )
}

/// What the specification says the rows are when what would land changes
/// `paths`: each limited context is required when a path is in its part.
fn expected(paths: &[&str]) -> Vec<(String, String)> {
    let touches = |prefix: &str| paths.iter().any(|p| p.starts_with(prefix));
    let mut out = vec![waiting("ci/all")];
    for (ctx, prefix, what) in [
        ("ci/db", "db/migrations/", "migration"),
        ("ci/docs", "docs/", "docs/**"),
        ("ci/web", "apps/web/", "web"),
    ] {
        out.push(if touches(prefix) {
            waiting(ctx)
        } else {
            not_required(ctx, what)
        });
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

#[test]
fn conf_review_28_checks_apply_where_the_diff_touches_for_every_tool() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let carol = writer(&s, &alice, "carol");
    protect(&s, &alice);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    // docs first, then the api project: web and migrations untouched.
    branch(
        &git,
        &w,
        &url,
        "git-stack",
        &[
            &[("docs/guide.md", Some(b"How to\n"))],
            &[("apps/api/main.go", Some(b"package main\n"))],
        ],
    );
    let mut paths = Vec::new();
    for b in with_jj_and_mixed(d.path(), &url, "git-stack") {
        paths.push(open(&s, &bob, &b));
    }
    let mut seen = Vec::new();
    for path in &paths {
        let m = mergeability(&s, &alice, path, None);
        let rows = checks(&m);
        assert_eq!(
            rows,
            expected(&["docs/guide.md", "apps/api/main.go"]),
            "{path}"
        );
        assert_eq!(m["mergeable"], false, "{path}");
        seen.push(rows);
        // Landing only the first change: the same, as it touches docs.
        let stack = api(&s, &alice, "GET", &format!("{path}/stack"), None).json();
        let first = crate::change_identity::ids(&stack)[0].clone();
        let prefix = mergeability(&s, &alice, path, Some(&first));
        assert_eq!(checks(&prefix), expected(&["docs/guide.md"]), "{path}");
    }
    // Git-made, jj-made, and mixed stacks: the same answers.
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    // Stacks may share their head commit, and with it its statuses: they
    // are reported once all were looked at.
    for path in &paths {
        // The applicable contexts pass; a failing status of one that
        // isn't required blocks nothing.
        let head = api(&s, &alice, "GET", path, None).json()["head_oid"]
            .as_str()
            .unwrap()
            .to_owned();
        for (ctx, state) in [
            ("ci/all", "success"),
            ("ci/docs", "success"),
            ("ci/web", "failure"),
        ] {
            let r = api(
                &s,
                &carol,
                "POST",
                &format!("/alice/demo/statuses/{head}"),
                Some(json!({"state": state, "context": ctx})),
            );
            assert!(r.status < 300, "{}", r.body);
        }
        let m = mergeability(&s, &alice, path, None);
        assert_eq!(m["mergeable"], true, "{path}: {m}");
        assert!(
            checks(&m).contains(&not_required("ci/web", "web")),
            "{path}: {m}"
        );
    }
}

#[test]
fn conf_review_28_every_change_counts_and_unreported_checks_keep_waiting() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    protect(&s, &alice);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    // Each fixture branch and the paths its changes touch: the rows
    // follow the specification for each.
    let cases: [(&str, &[Commit<'_>], &[&str]); 4] = [
        ("readme", &[&[("README", Some(b"more\n"))]], &[]),
        (
            "web-and-db",
            &[
                &[("apps/web/a.ts", Some(b"a\n"))],
                &[("DB/Migrations/0001.sql", Some(b"x\n"))],
            ],
            &["apps/web/a.ts", "db/migrations/0001.sql"],
        ),
        // A change a later one undoes still counts: the first change
        // touches web, though the whole diff doesn't.
        (
            "undone",
            &[
                &[("apps/web/index.ts", Some(b"changed\n"))],
                &[("apps/web/index.ts", Some(b"export {};\n"))],
            ],
            &["apps/web/index.ts"],
        ),
        (
            "deleted",
            &[&[("apps/web/index.ts", None)]],
            &["apps/web/index.ts"],
        ),
    ];
    for (name, commits, touched) in cases {
        branch(&git, &w, &url, name, commits);
        let path = open(&s, &bob, name);
        let m = mergeability(&s, &alice, &path, None);
        // The fixture's paths are lowercase; the match ignores case.
        assert_eq!(checks(&m), expected(touched), "{name}: {m}");
        assert_eq!(m["mergeable"], false, "{name}: ci/all never reported");
    }
}

#[test]
fn conf_review_28_names_out_of_effect_fail_closed() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let r = api(
        &s,
        &alice,
        "POST",
        "/alice/demo/protections",
        Some(json!({
            "pattern": "main",
            "required_approvals": 0,
            "required_status_contexts": ["ci/broken", "ci/mobile"],
            "status_applies_to": {
                "ci/mobile": {"projects": ["mobile"]},
                "ci/broken": {"classes": ["broken"]},
            },
        })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let (w, url) = repo(&s, &git, d.path());
    branch(&git, &w, &url, "topic", &[&[("README", Some(b"more\n"))]]);
    let path = open(&s, &bob, "topic");
    let m = mergeability(&s, &alice, &path, None);
    assert_eq!(
        checks(&m),
        vec![
            (
                "pending".to_owned(),
                "ci/broken: no status yet. Required, as path class broken has errors in .slath/paths.toml on the default branch.".to_owned()
            ),
            (
                "pending".to_owned(),
                "ci/mobile: no status yet. Required, as project mobile isn't defined on the default branch.".to_owned()
            ),
        ]
    );
}

#[test]
fn conf_review_28_saving_checks_the_entries() {
    let s = TestServer::start();
    let alice = token(&s, "alice");
    let bob = writer(&s, &alice, "bob");
    let post = |t: &str, entry: Value| {
        api(
            &s,
            t,
            "POST",
            "/alice/demo/protections",
            Some(json!({
                "pattern": "main",
                "required_status_contexts": ["ci/web"],
                "status_applies_to": entry,
            })),
        )
    };
    let many: Vec<String> = (0..21).map(|i| format!("p{i}")).collect();
    for entry in [
        json!({"ci/other": {"projects": ["web"]}}),
        json!({"ci/web": {"projects": ["Web"]}}),
        json!({"ci/web": {"paths": ["/docs"]}}),
        json!({"ci/web": {"projects": many}}),
    ] {
        let r = post(&alice, entry.clone());
        assert_eq!(r.status, 422, "{entry}: {}", r.body);
        assert!(r.body.contains("status_applies_to"), "{}", r.body);
    }
    // Someone who can't manage protection learns nothing from the body.
    let r = post(&bob, json!({"ci/other": {}}));
    assert_eq!(r.status, 403, "{}", r.body);
    let outsider = {
        s.create_user("mallory", slath_tests::server::PASSWORD, false);
        token(&s, "mallory")
    };
    let r = api(
        &s,
        &outsider,
        "POST",
        "/alice/nothing-here/protections",
        Some(json!({"pattern": "main", "status_applies_to": {"x": {}}})),
    );
    assert_eq!(r.status, 404, "{}", r.body);
    // An empty entry is no entry: always required.
    let r = post(&alice, json!({"ci/web": {}}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["status_applies_to"], json!({}));
}
