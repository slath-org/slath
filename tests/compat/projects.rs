// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Projects inside a repository (REVIEW-27): named directories from
//! `.slath/projects.toml` and the workspace manifests on the default
//! branch, detected ones labeled as such, invalid entries reported, and
//! only readers see them.

use serde_json::{Value, json};
use slath_tests::http::create_token;
use slath_tests::server::{GitClient, PASSWORD};

use crate::facts::write;
use crate::owners::{APP, Org, org};

const PROJECTS_TOML: &str = r#"
[web]
root = "apps/web"
description = "The web front end."
labels = ["frontend", "nolabel"]

[admin]
root = "apps/web/admin"

[engine]
root = "crates/core"

[web-copy]
root = "apps/web"

[Bad]
root = "x"
"#;

/// Pushes the fixture's default branch: the file above, a Cargo workspace
/// with two members (one replaced by `engine`), and owner files.
pub(crate) fn seed(o: &Org, git: &GitClient, w: &std::path::Path) {
    let issues = create_token(
        &mut o.s.login("alice", PASSWORD),
        "alice-issues",
        &["issues:write", "repo:read"],
    );
    let r = o.api(
        &issues,
        "POST",
        "/labels",
        Some(json!({"name": "frontend", "color": "00aa00"})),
    );
    assert!(r.status < 300, "{}", r.body);
    git.ok(w, &["init", "-q", "-b", "main"]);
    for (p, b) in [
        (".slath/projects.toml", PROJECTS_TOML.as_bytes()),
        (
            "Cargo.toml",
            b"[workspace]\nmembers = [\"crates/*\"]\n".as_slice(),
        ),
        (
            "crates/core/Cargo.toml",
            b"[package]\nname = \"core\"\n".as_slice(),
        ),
        (
            "crates/http/Cargo.toml",
            b"[package]\nname = \"http\"\n".as_slice(),
        ),
        (
            "apps/web/README.md",
            b"# Web\n\nThe front end.\n".as_slice(),
        ),
        ("apps/web/admin/index.ts", b"admin\n".as_slice()),
        ("OWNERS.toml", b"owners = [\"dave\"]\n".as_slice()),
        ("apps/web/OWNERS.toml", b"owners = [\"carol\"]\n".as_slice()),
        ("README", b"app\n".as_slice()),
    ] {
        write(w, p, b);
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "init"]);
    git.ok(w, &["push", "-q", &o.s.url(&APP), "main"]);
}

fn listed(v: &Value) -> Vec<(String, String, Value, Value)> {
    v["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_owned(),
                p["root"].as_str().unwrap().to_owned(),
                p["detected"].clone(),
                p["owners"].clone(),
            )
        })
        .collect()
}

#[test]
fn conf_review_27_projects_come_from_the_default_branch_and_readers_see_them() {
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);

    let r = o.api(&o.alice, "GET", "/projects", None);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(
        listed(&v),
        vec![
            (
                "admin".into(),
                "apps/web/admin".into(),
                Value::Null,
                json!(["carol", "dave"])
            ),
            (
                "engine".into(),
                "crates/core".into(),
                Value::Null,
                json!(["dave"])
            ),
            (
                "http".into(),
                "crates/http".into(),
                json!("cargo"),
                json!(["dave"])
            ),
            (
                "web".into(),
                "apps/web".into(),
                Value::Null,
                json!(["carol", "dave"])
            ),
        ]
    );
    assert_eq!(v["has_file"], true);
    let web = &v["projects"][3];
    assert_eq!(web["description"], "The web front end.");
    assert_eq!(web["labels"], json!(["frontend"]));
    let messages = |k: &str| -> Vec<(Value, String)> {
        v[k].as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["project"].clone(),
                    e["message"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(
        messages("errors"),
        vec![
            (
                json!("Bad"),
                "The project name must start with a lowercase letter.".into()
            ),
            (
                json!("web-copy"),
                "Has the same root as web; only web applies.".into()
            ),
        ]
    );
    assert_eq!(
        messages("notices"),
        vec![
            (
                json!("admin"),
                "admin's root apps/web/admin is inside web's; changes there touch both.".into()
            ),
            (
                json!("web"),
                "The label nolabel isn't one of the repository's; it's left out.".into()
            ),
        ]
    );

    let p = o.api(&o.alice, "GET", "/projects/web", None);
    assert_eq!(p.status, 200, "{}", p.body);
    let p = p.json();
    assert_eq!(p["root"], "apps/web");
    assert_eq!(p["owners"], json!(["carol", "dave"]));
    let commits = p["recent_commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1, "{p}");
    assert_eq!(commits[0]["subject"], "init");
    assert_eq!(
        o.api(&o.alice, "GET", "/projects/web-copy", None).status,
        404
    );
    assert_eq!(o.api(&o.alice, "GET", "/projects/nope", None).status, 404);

    // A branch's own file changes nothing: only the default branch counts.
    git.ok(&w, &["switch", "-q", "-c", "other"]);
    write(
        &w,
        ".slath/projects.toml",
        b"detect = []\n[elsewhere]\nroot = \"x\"\n",
    );
    git.ok(&w, &["commit", "-q", "-am", "other projects"]);
    git.ok(&w, &["push", "-q", &o.s.url(&APP), "other"]);
    assert_eq!(
        listed(&o.api(&o.alice, "GET", "/projects", None).json()).len(),
        4
    );

    // Readers see them; others get 404, as for the repository.
    let bob = o.token("bob");
    assert_eq!(o.api(&bob, "GET", "/projects", None).status, 200);
    o.s.create_user("eve", PASSWORD, false);
    let eve = o.token("eve");
    let r = o.api(&eve, "GET", "/projects", None);
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(o.api(&eve, "GET", "/projects/web", None).status, 404);
}

/// The names in a `projects` fact.
fn touched(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap_or_else(|| panic!("no projects in {v}"))
        .iter()
        .map(|p| p["project"].as_str().unwrap())
        .collect()
}

#[test]
fn conf_review_27_merge_requests_touch_projects_for_every_tool() {
    use crate::facts::with_jj_and_mixed;
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);
    git.ok(&w, &["switch", "-q", "-c", "git-stack"]);
    // First: below two nested roots, and a rename out of engine into
    // http; second: the root folder and a file that only looks like web.
    write(&w, "apps/web/admin/new.ts", b"new\n");
    git.ok(
        &w,
        &["mv", "crates/core/Cargo.toml", "crates/http/Core.toml"],
    );
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "First"]);
    write(&w, "README", b"app, changed\n");
    write(&w, "apps/website.txt", b"not web\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Second"]);
    git.ok(&w, &["push", "-q", &o.s.url(&APP), "git-stack"]);

    for branch in with_jj_and_mixed(d.path(), &o.s.url(&APP), "git-stack") {
        let path = o.open(&o.alice, &branch);
        let f = o
            .api(&o.alice, "GET", &format!("{path}/facts"), None)
            .json();
        assert_eq!(
            f["projects"],
            json!([
                {"project": "admin", "paths": ["apps/web/admin/new.ts"]},
                {"project": "engine", "paths": ["crates/core/Cargo.toml"]},
                {"project": "http", "paths": ["crates/http/Core.toml"]},
                {"project": "web", "paths": ["apps/web/admin/new.ts"]},
            ]),
            "{branch}: {f}"
        );
        let stack = o
            .api(&o.alice, "GET", &format!("{path}/stack"), None)
            .json();
        let top = stack["entries"][1]["commit_oid"]
            .as_str()
            .unwrap()
            .to_owned();
        let f = o
            .api(&o.alice, "GET", &format!("{path}/facts?commit={top}"), None)
            .json();
        assert!(touched(&f["projects"]).is_empty(), "{branch}: {f}");
    }
}

#[test]
fn conf_review_27_lists_filter_merge_requests_by_project() {
    let mut o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);
    let url = o.s.url(&APP);
    // web (inside admin too) and http, each on its own branch.
    for (branch, path) in [
        ("to-admin", "apps/web/admin/x.ts"),
        ("to-http", "crates/HTTP/x.rs"),
    ] {
        git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
        write(&w, path, b"x\n");
        git.ok(&w, &["add", "-A"]);
        git.ok(&w, &["commit", "-q", "-m", branch]);
        git.ok(&w, &["push", "-q", &url, branch]);
    }
    let admin = o.open(&o.alice, "to-admin");
    let http = o.open(&o.alice, "to-http");
    let numbers = |o: &Org, q: &str| -> Vec<String> {
        let r = o.api(
            &o.alice,
            "GET",
            &format!("/merge-requests?state=all&{q}"),
            None,
        );
        assert_eq!(r.status, 200, "{q}: {}", r.body);
        r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| format!("/merge-requests/{}", m["number"]))
            .collect()
    };
    assert_eq!(numbers(&o, "project=web"), [admin.as_str()]);
    assert_eq!(numbers(&o, "project=admin"), [admin.as_str()]);
    // Folders match ignoring case, as path classes do.
    assert_eq!(numbers(&o, "project=http"), [http.as_str()]);
    assert!(numbers(&o, "project=engine").is_empty());
    let r = o.api(&o.alice, "GET", "/merge-requests?project=nope", None);
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("project"), "{}", r.body);
    o.s.create_user("eve", PASSWORD, false);
    let eve = o.token("eve");
    assert_eq!(
        o.api(&eve, "GET", "/merge-requests?project=web", None)
            .status,
        404
    );

    // Revisions from before folders were recorded match no project until
    // the background migration fills them in.
    o.s.db.execute(
        "UPDATE mr_revisions SET dirs = NULL;
         UPDATE background_migrations SET state = 'pending', cursor = NULL, processed = 0,
                finished_at = NULL WHERE name = 'mr_revision_dirs'",
    );
    assert!(numbers(&o, "project=web").is_empty());
    o.s.start_again(&slath_tests::server::slath_bin()).unwrap();
    crate::fork_merge_requests::eventually(&o.s, "folders not filled in", || {
        numbers(&o, "project=web") == [admin.as_str()]
    });
    assert_eq!(numbers(&o, "project=http"), [http.as_str()]);
}

#[test]
fn conf_review_27_issues_name_a_project_and_keep_it() {
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);
    let alice = create_token(
        &mut o.s.login("alice", PASSWORD),
        "alice-triage",
        &["issues:write", "repo:read"],
    );
    let open = |project: Value| {
        o.api(
            &alice,
            "POST",
            "/issues",
            Some(json!({"title": "t", "project": project})),
        )
    };
    // A new issue starts with its project's labels; unknown ones stay out.
    let r = open(json!("web"));
    assert_eq!(r.status, 201, "{}", r.body);
    let web = r.json();
    assert_eq!(web["project"], "web");
    assert_eq!(web["labels"], json!(["frontend"]), "{web}");
    let n = web["number"].as_i64().unwrap();
    let r = open(json!("nope"));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("project"), "{}", r.body);
    let other = open(Value::Null).json();
    assert_eq!(other["project"], Value::Null);
    // Opening needs only issues:write, with a project too.
    let writer = create_token(
        &mut o.s.login("alice", PASSWORD),
        "alice-issues-only",
        &["issues:write"],
    );
    let r = o.api(
        &writer,
        "POST",
        "/issues",
        Some(json!({"title": "t", "project": "web"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["labels"], json!(["frontend"]));
    let still_web = r.json()["number"].as_i64().unwrap();

    // Triagers move it to another project, which the timeline says.
    let path = format!("/issues/{n}");
    let r = o.api(&alice, "PATCH", &path, Some(json!({"project": "engine"})));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["project"], "engine");
    let r = o.api(&alice, "PATCH", &path, Some(json!({"project": "x-y"})));
    assert_eq!(r.status, 422, "{}", r.body);
    let page =
        o.s.login("alice", PASSWORD)
            .get(&format!("/acme/app/issues/{n}"))
            .body;
    assert!(
        page.contains("moved this from the project web to engine"),
        "{page}"
    );
    let numbers = |q: &str| -> Vec<i64> {
        let r = o.api(&alice, "GET", &format!("/issues?state=all&{q}"), None);
        assert_eq!(r.status, 200, "{q}: {}", r.body);
        r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["number"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(numbers("project=engine"), [n]);
    assert_eq!(numbers("project=web"), [still_web]);

    // Outsiders can't see or set it.
    o.s.create_user("eve", PASSWORD, false);
    let eve = create_token(
        &mut o.s.login("eve", PASSWORD),
        "eve",
        &["issues:write", "repo:read"],
    );
    let r = o.api(&eve, "PATCH", &path, Some(json!({"project": "web"})));
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(
        o.api(&eve, "GET", "/issues?project=engine", None).status,
        404
    );

    // When the project goes away, the issue keeps its name and the list
    // still finds it; the page shows it without a link.
    write(
        &w,
        ".slath/projects.toml",
        b"detect = []\n[web]\nroot = \"apps/web\"\n",
    );
    git.ok(&w, &["commit", "-q", "-am", "drop engine"]);
    git.ok(&w, &["push", "-q", &o.s.url(&APP), "main"]);
    assert_eq!(numbers("project=engine"), [n]);
    let page =
        o.s.login("alice", PASSWORD)
            .get(&format!("/acme/app/issues/{n}"))
            .body;
    assert!(page.contains("no longer a project"), "{page}");
    assert!(!page.contains("/acme/app/projects/engine"), "{page}");
    // Clearing it with an empty name.
    let r = o.api(&alice, "PATCH", &path, Some(json!({"project": ""})));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["project"], Value::Null);
}

#[test]
fn conf_review_27_a_projects_page_counts_its_open_work() {
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);
    let url = o.s.url(&APP);
    for (branch, path) in [("to-web", "apps/web/x.ts"), ("to-http", "crates/http/x.rs")] {
        git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
        write(&w, path, b"x\n");
        git.ok(&w, &["add", "-A"]);
        git.ok(&w, &["commit", "-q", "-m", branch]);
        git.ok(&w, &["push", "-q", &url, branch]);
    }
    let web_mr = o.open(&o.alice, "to-web");
    o.open(&o.alice, "to-http");
    let issues = create_token(
        &mut o.s.login("alice", PASSWORD),
        "alice-work",
        &["issues:write", "repo:read"],
    );
    let r = o.api(
        &issues,
        "POST",
        "/issues",
        Some(json!({"title": "Broken layout", "project": "web"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);

    let p = o.api(&o.alice, "GET", "/projects/web", None).json();
    let mrs = &p["open_merge_requests"];
    assert_eq!(mrs["count"], 1, "{p}");
    assert_eq!(mrs["not_computed"], 0, "{p}");
    let by_tone: i64 = ["ready", "blocking", "waiting"]
        .iter()
        .map(|k| mrs[k].as_i64().unwrap())
        .sum();
    assert_eq!(by_tone, 1, "{p}");
    assert_eq!(
        format!("/merge-requests/{}", mrs["items"][0]["number"]),
        web_mr
    );
    assert!(mrs["items"][0]["readiness"]["tone"].is_string(), "{p}");
    assert_eq!(p["open_issues"]["count"], 1, "{p}");
    assert_eq!(p["open_issues"]["items"][0]["title"], "Broken layout");
    // Nothing touches or names engine.
    let e = o.api(&o.alice, "GET", "/projects/engine", None).json();
    assert_eq!(e["open_merge_requests"]["count"], 0, "{e}");
    assert_eq!(e["open_issues"]["count"], 0, "{e}");

    // The page shows the same: a bar and the rows, and the issue.
    let page =
        o.s.login("alice", PASSWORD)
            .get("/acme/app/projects/web")
            .body;
    assert!(page.contains("readiness-bar"), "{page}");
    assert!(page.contains("Broken layout"), "{page}");
    assert!(page.contains("/acme/app/issues/new?project=web"), "{page}");

    // The Projects tab counts the same per project: web's row has a bar
    // and its issue, engine's neither.
    let tab = o.s.login("alice", PASSWORD).get("/acme/app/projects").body;
    let row = |name: &str| -> String {
        let start = tab
            .find(&format!("/acme/app/projects/{name}\""))
            .unwrap_or_else(|| panic!("no row for {name}: {tab}"));
        let end = tab[start..].find("</li>").unwrap() + start;
        tab[start..end].to_owned()
    };
    assert!(row("web").contains("readiness-bar"), "{}", row("web"));
    assert!(row("web").contains("1 open issue<"), "{}", row("web"));
    assert!(row("http").contains("readiness-bar"), "{}", row("http"));
    assert!(!row("http").contains("open issue"), "{}", row("http"));
    assert!(
        !row("engine").contains("readiness-bar"),
        "{}",
        row("engine")
    );

    // Without issues, there's no issue section.
    o.s.db
        .execute("UPDATE repositories SET issues_enabled = false");
    let p = o.api(&o.alice, "GET", "/projects/web", None).json();
    assert_eq!(p["open_issues"], Value::Null, "{p}");
    assert_eq!(p["open_merge_requests"]["count"], 1, "{p}");
}

#[test]
fn conf_review_27_watchers_hear_of_their_projects() {
    // Owners get review requests, a stronger reason than watching, so
    // the watchers here own nothing they watch (dave owns everything,
    // carol apps/web), and only notifications for watching count.
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    seed(&o, &git, &w);
    let token = |user: &str| {
        create_token(
            &mut o.s.login(user, PASSWORD),
            &format!("{user}-watch"),
            &["user:write", "repo:read"],
        )
    };
    let (bob, carol) = (token("bob"), token("carol"));
    let watch = |t: &str, name: &str| {
        o.api(
            t,
            "PUT",
            &format!("/projects/{name}/subscription"),
            Some(json!({"state": "watching"})),
        )
        .status
    };
    // bob watches web, carol http.
    assert_eq!(watch(&bob, "web"), 204);
    assert_eq!(watch(&carol, "http"), 204);
    assert_eq!(watch(&bob, "nope"), 404);
    let r = o.api(
        &bob,
        "PUT",
        "/projects/web/subscription",
        Some(json!({"state": "ignoring"})),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    let watching = |t: &str, name: &str| {
        o.api(t, "GET", &format!("/projects/{name}"), None).json()["watching"].clone()
    };
    assert_eq!(watching(&bob, "web"), true);
    assert_eq!(watching(&carol, "web"), false);
    // Outsiders can't watch.
    o.s.create_user("eve", PASSWORD, false);
    assert_eq!(watch(&token("eve"), "web"), 404);

    let settle = || {
        crate::fork_merge_requests::eventually(&o.s, "jobs left", || {
            o.s.db.query_one(
                "SELECT count(*)::text FROM jobs
                  WHERE kind IN ('mr.sync', 'notify.fanout', 'email.send')
                    AND state IN ('ready', 'running')",
            ) == "0"
        });
    };
    // What `t` heard about as a watcher.
    let heard = |t: &str| -> Vec<(String, i64, String)> {
        settle();
        let r =
            o.s.client()
                .api("GET", "/api/v1/notifications?all=true", Some(t), None);
        assert_eq!(r.status, 200, "{}", r.body);
        let mut v: Vec<_> = r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["reason"] == "watching")
            .map(|i| {
                (
                    i["subject_type"].as_str().unwrap().to_owned(),
                    i["number"].as_i64().unwrap(),
                    i["reason"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let push = |branch: &str, path: &str| {
        git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
        write(&w, path, b"x\n");
        git.ok(&w, &["add", "-A"]);
        git.ok(&w, &["commit", "-q", "-m", branch]);
        git.ok(&w, &["push", "-q", &o.s.url(&APP), branch]);
        let p = o.open(&o.alice, branch);
        p.rsplit('/').next().unwrap().parse::<i64>().unwrap()
    };

    // An issue naming web reaches web's watcher only.
    let issues = create_token(
        &mut o.s.login("alice", PASSWORD),
        "alice-issues-w",
        &["issues:write", "repo:read"],
    );
    let r = o.api(
        &issues,
        "POST",
        "/issues",
        Some(json!({"title": "Broken layout", "project": "web"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let issue = r.json()["number"].as_i64().unwrap();
    assert_eq!(heard(&bob), [("issue".into(), issue, "watching".into())]);
    assert!(heard(&carol).is_empty());

    // A merge request changing apps/web/admin touches web (and admin);
    // one changing crates/http touches http.
    let web_mr = push("to-admin", "apps/web/admin/x.ts");
    let http_mr = push("to-http", "crates/http/x.rs");
    assert_eq!(
        heard(&bob),
        [
            ("issue".into(), issue, "watching".into()),
            ("merge_request".into(), web_mr, "watching".into()),
        ]
    );
    assert_eq!(
        heard(&carol),
        [("merge_request".into(), http_mr, "watching".into())]
    );

    // Ignoring the repository wins over watching a project.
    o.s.db.execute(
        "INSERT INTO subscriptions (user_id, subject_kind, subject_id, repo_id, state)
         SELECT u.id, 'repo', r.id, r.id, 'ignoring' FROM users u
           JOIN namespaces n ON n.id = u.namespace_id, repositories r
          WHERE n.name = 'carol' AND r.name = 'app'",
    );
    push("to-http-2", "crates/http/y.rs");
    assert_eq!(
        heard(&carol),
        [("merge_request".into(), http_mr, "watching".into())]
    );

    // Stopping works, also for a name that isn't a project.
    let r = o.api(&bob, "DELETE", "/projects/web/subscription", None);
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(watching(&bob, "web"), false);
    let r = o.api(&bob, "DELETE", "/projects/gone/subscription", None);
    assert_eq!(r.status, 204, "{}", r.body);
}
