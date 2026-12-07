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
