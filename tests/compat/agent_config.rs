// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files that make an agent or editor run something are guarded like CI
//! workflows, and a merge request says so before anybody opens them:
//! `conf_agent_30_*`.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD};

use crate::facts::{with_jj_and_mixed, write};
use crate::fork_merge_requests::eventually;
use crate::jj::{Jj, jj_binaries};
use crate::work_orders::World;

const CONFIG: [&str; 5] = [
    ".agents/skills/release/SKILL.md",
    ".claude/settings.json",
    ".github/hooks/check.json",
    ".vscode/tasks.json",
    "web/.mcp.json",
];
const RULES: &str = ".cursor/rules/style.mdc";
const REFUSED: &str = "bots can't change sensitive paths";

/// `main`, and a stack whose second commit has configuration of each kind.
fn stack(git: &GitClient, w: &Path) {
    std::fs::create_dir_all(w).unwrap();
    git.ok(w, &["init", "-q", "-b", "main"]);
    let commit = |message: &str| {
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", message]);
    };
    write(w, "README.md", b"demo\n");
    commit("init");
    git.ok(w, &["switch", "-q", "-c", "git-stack"]);
    write(w, "src/lib.rs", b"fn a() {}\n");
    commit("First");
    for path in CONFIG.iter().chain([&RULES]) {
        write(w, path, b"{}\n");
    }
    commit("Second");
}

#[test]
fn conf_agent_30_a_merge_request_names_agent_configuration() {
    let w = World::start();
    let (git, d) = (GitClient::new(), tempfile::tempdir().unwrap());
    let work = d.path().join("work");
    stack(&git, &work);
    let url = w.s.url(&DEMO);
    git.ok(&work, &["push", "-q", &url, "main", "git-stack"]);
    let maintain = json!({"role": "maintain"});
    let r = w.api(&w.alice, "PUT", "/collaborators/carol", Some(maintain));
    assert!(r.status < 300, "{}", r.body);
    let rule = json!({"pattern": "main", "required_approvals": 0});
    let r = w.api(&w.alice, "POST", "/protections", Some(rule));
    assert_eq!(r.status, 200, "{}", r.body);

    for branch in with_jj_and_mixed(d.path(), &url, "git-stack") {
        let new = json!({"source_branch": branch, "title": branch});
        let r = w.api(&w.bob, "POST", "/merge-requests", Some(new));
        assert_eq!(r.status, 201, "{}", r.body);
        let path = format!("/merge-requests/{}", r.json()["number"]);
        let get = |path: &str| w.api(&w.bob, "GET", path, None).json();
        eventually(&w.s, "no first revision", || get(&path)["revisions"] == 1);

        let facts = get(&format!("{path}/facts"));
        let classes = json!([
            {"class": "agent-config", "paths": CONFIG},
            {"class": "instructions", "paths": [RULES]},
        ]);
        assert_eq!(facts["classes"], classes, "{branch}");
        let sensitive = facts["sensitive_paths"].as_array().unwrap();
        assert_eq!(sensitive.len(), CONFIG.len() + 1, "{branch}: {facts}");

        // Only a maintainer's approval lets it land.
        let rule = || {
            let state = get(&format!("{path}/mergeability"));
            let rules = state["requirements"].as_array().unwrap().iter();
            let mut rules = rules.filter(|rule| rule["key"] == "sensitive_paths");
            rules.next().unwrap()["state"].clone()
        };
        let reviews = format!("{path}/reviews");
        let approve = |who: &str| {
            let approval = Some(json!({"verdict": "approve"}));
            let r = w.api(who, "POST", &reviews, approval);
            assert_eq!(r.status, 201, "{}", r.body);
        };
        approve(&w.agent);
        assert_eq!(rule(), "unmet", "{branch}");
        approve(&w.carol);
        assert_eq!(rule(), "met", "{branch}");

        // The menu with the commands for a checkout says it first.
        let page =
            w.s.login("bob", PASSWORD)
                .get(&format!("/alice/demo{path}"));
        assert_eq!(page.status, 200, "{}", page.body);
        let (_, menu) = page
            .body
            .split_once("Changes agent configuration: ")
            .unwrap();
        let (named, commands) = menu.split_once("</p>").unwrap();
        for path in &CONFIG[..3] {
            assert!(named.contains(&format!("<code>{path}</code>")), "{named}");
        }
        assert!(named.contains(", and 2 more."), "{named}");
        assert!(commands.contains("git fetch origin refs/merge-requests/"));
        let line = "Agent configuration, can run code when opened";
        assert!(page.body.contains(line), "{branch}");
    }
}

#[test]
fn conf_agent_30_instructions_alone_are_no_configuration() {
    let w = World::start();
    let (git, d) = (GitClient::new(), tempfile::tempdir().unwrap());
    let work = d.path();
    git.ok(work, &["init", "-q", "-b", "main"]);
    let push = |branch: &str| {
        git.ok(work, &["add", "-A"]);
        git.ok(work, &["commit", "-q", "-m", branch]);
        git.ok(work, &["push", "-q", &w.s.url(&DEMO), branch]);
    };
    write(work, "README.md", b"demo\n");
    push("main");
    git.ok(work, &["switch", "-q", "-c", "rules"]);
    write(work, RULES, b"Be brief.\n");
    push("rules");
    let new = json!({"source_branch": "rules", "title": "Rules"});
    let r = w.api(&w.bob, "POST", "/merge-requests", Some(new));
    assert_eq!(r.status, 201, "{}", r.body);
    let path = format!("/merge-requests/{}", r.json()["number"]);
    let get = |path: &str| w.api(&w.bob, "GET", path, None).json();
    eventually(&w.s, "no first revision", || get(&path)["revisions"] == 1);
    let classes: Value = json!([{"class": "instructions", "paths": [RULES]}]);
    assert_eq!(get(&format!("{path}/facts"))["classes"], classes);
    let page =
        w.s.login("bob", PASSWORD)
            .get(&format!("/alice/demo{path}"));
    assert!(page.body.contains("Check out"), "{}", page.body);
    assert!(!page.body.contains("Changes agent configuration"));
}

#[test]
fn conf_agent_30_bots_cannot_push_agent_configuration() {
    let w = World::start();
    let (git, d) = (GitClient::new(), tempfile::tempdir().unwrap());
    let work = d.path().join("work");
    stack(&git, &work);
    git.ok(&work, &["push", "-q", &w.s.url(&DEMO), "main"]);
    let bot = format!("http://git:{}@{}/alice/demo.git", w.agent, w.s.addr);
    let refused = |error: &str| {
        assert!(error.contains(REFUSED), "{error}");
        for path in CONFIG {
            assert!(error.contains(path), "{path}: {error}");
        }
    };
    refused(&git.fails(&work, &["push", "-q", &bot, "git-stack"]));
    // What comes before it is fine.
    git.ok(&work, &["push", "-q", &bot, "git-stack~1:refs/heads/first"]);

    let Some((version, bin)) = jj_binaries().into_iter().last() else {
        return;
    };
    let jj = Jj::new(&version, &bin);
    let clone = |name: &str| {
        let at = d.path().join(name);
        jj.ok(d.path(), &["git", "clone", &bot, name]);
        at
    };
    let push = |at: &Path| {
        jj.ok(at, &["bookmark", "create", "agent", "-r", "@"]);
        let out = jj.run(at, &["git", "push", "--bookmark", "agent"]);
        assert!(!out.status.success(), "a bot's push with jj was accepted");
        refused(&String::from_utf8_lossy(&out.stderr));
    };
    // All of it made by jj.
    let at = clone("jj");
    for path in CONFIG {
        write(&at, path, b"{}\n");
    }
    jj.ok(&at, &["describe", "-m", "Configure"]);
    push(&at);
    // Made by Git, with a harmless change of jj above it.
    let at = clone("mixed");
    let from = work.to_str().unwrap();
    jj.ok(&at, &["git", "remote", "add", "work", from]);
    jj.ok(
        &at,
        &["git", "fetch", "--remote", "work", "--branch", "git-stack"],
    );
    jj.ok(&at, &["new", "git-stack@work"]);
    write(&at, "src/b.rs", b"fn b() {}\n");
    jj.ok(&at, &["describe", "-m", "Third"]);
    push(&at);
}
