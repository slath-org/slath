// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agent context scoped to a part of a monorepo: a work order with a path
//! scope gets the instruction files on the way from the root to its
//! scope, from the root down; its tree lists only the scope's files; and
//! its sparse-checkout commands select the scope with Git and with jj.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient};

use crate::facts::write;
use crate::jj::{Jj, jj_binaries};
use crate::work_orders::{World, bot, url_with, wait_revisions};

fn get(w: &World, token: &str, path: &str) -> Value {
    let r = w.api(token, "GET", path, None);
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    r.json()
}

/// The paths of an `instructions` object, in the order delivered.
fn delivered(i: &Value) -> Vec<String> {
    i["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect()
}

/// A monorepo on main with instruction files at several depths.
fn monorepo(w: &World, git: &GitClient, p: &Path) {
    git.ok(p, &["init", "-q", "-b", "main"]);
    for f in [
        "AGENTS.md",
        ".cursor/rules/style.mdc",
        "apps/AGENTS.md",
        "apps/web/AGENTS.md",
        "apps/web/src/CLAUDE.md",
        "apps/web/src/main.ts",
        "apps/web/src/view.ts",
        "apps/web/package.json",
        "apps/webby/AGENTS.md",
        "apps/webby/x.ts",
        "apps/api/AGENTS.md",
        "apps/api/main.rs",
        "libs/AGENTS.md",
        "libs/util.rs",
        "README",
    ] {
        write(p, f, format!("{f}\n").as_bytes());
    }
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "init"]);
    git.ok(p, &["push", "-q", &w.s.url(&DEMO), "main"]);
}

/// Issue #1 delegated to the bot `claimer` with `extra` fields, claimed:
/// the bot's claim token and the task token.
fn order(w: &World, extra: Value) -> (String, String) {
    let claimer = bot(&w.s, "alice", "claimer", "work_orders:claim");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/claimer",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = w.delegate(&w.bob, {
        let mut o = json!({"bot": "claimer"});
        o.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        o
    });
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.api(&claimer, "POST", "/work-orders/1/claim", None);
    assert_eq!(r.status, 201, "{}", r.body);
    let task = r.json()["token"].as_str().unwrap().to_owned();
    (claimer, task)
}

#[test]
fn conf_agent_24_a_scoped_order_gets_the_instructions_on_the_way_to_its_scope() {
    let w = World::start();
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    monorepo(&w, &git, p);
    let (_, task) = order(&w, json!({"scope": ["apps/web/**"], "plan": "optional"}));

    // From the root down; nothing beside the way (apps/api, apps/webby,
    // libs).
    let on_the_way = [
        ".cursor/rules/style.mdc",
        "AGENTS.md",
        "apps/AGENTS.md",
        "apps/web/AGENTS.md",
        "apps/web/src/CLAUDE.md",
    ];
    assert_eq!(delivered(&get(&w, &task, "/instructions")), on_the_way);
    // A person reading the repository's gets every file, by path.
    let all = delivered(&get(&w, &w.alice, "/instructions"));
    assert_eq!(all.len(), 8, "{all:?}");
    assert!(all.is_sorted(), "{all:?}");

    // An approved plan's paths narrow it further.
    let r = w.api(
        &task,
        "POST",
        "/work-orders/1/plans",
        Some(json!({"approach": "Only the view.", "paths": ["apps/web/src/view.ts"]})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.api(&w.bob, "POST", "/work-orders/1/plans/1/approve", None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(delivered(&get(&w, &task, "/instructions")), on_the_way);
    let o = get(&w, &task, "/work-orders/1");
    assert_eq!(
        o["sparse_checkout"],
        json!({"directories": ["apps/web/src"],
               "git": "git sparse-checkout set --cone -- apps/web/src",
               "jj": "jj sparse set --clear --add apps/web/src"})
    );

    // The order's merge request: everyone reading it sees what the agent
    // got, in its instructions, the iteration, and the state read.
    let url = url_with(&w, &task);
    git.ok(p, &["switch", "-q", "-c", "wo/1/view"]);
    write(p, "apps/web/src/view.ts", b"better\n");
    git.ok(p, &["commit", "-q", "-am", "Better view"]);
    git.ok(p, &["push", "-q", &url, "wo/1/view"]);
    let r = w.api(
        &task,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "wo/1/view", "title": "Better view"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    wait_revisions(&w, n, 1);
    for token in [&task, &w.alice] {
        let i = get(&w, token, &format!("/merge-requests/{n}/instructions"));
        assert_eq!(delivered(&i), on_the_way);
        let it = get(&w, token, &format!("/merge-requests/{n}/iteration"));
        assert_eq!(it["instructions"], i);
        assert_eq!(it["work_order"]["sparse_checkout"], o["sparse_checkout"]);
        let state = get(&w, token, &format!("/merge-requests/{n}/state"));
        let item = state["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["kind"] == "instructions")
            .unwrap()
            .clone();
        assert_eq!(item["value"], i);
    }

    // An order without a scope gets everything, by path, and no sparse
    // checkout; nor does a scope that reaches the root folder.
    let w2 = World::start();
    let dir2 = tempfile::tempdir().unwrap();
    monorepo(&w2, &git, dir2.path());
    let (_, task2) = order(&w2, json!({"scope": ["*.md", "apps/web/**"]}));
    assert_eq!(delivered(&get(&w2, &task2, "/instructions")).len(), 8);
    assert_eq!(
        get(&w2, &task2, "/work-orders/1")["sparse_checkout"],
        Value::Null
    );
}

#[test]
fn conf_agent_24_scoped_trees_list_only_the_scope() {
    let w = World::start_with("[limits]\nscope_tree_max_paths = 2\n");
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    monorepo(&w, &git, p);
    let (claimer, task) = order(&w, json!({"scope": ["apps/web/**", "libs/*.rs"]}));
    let main = git.ok(p, &["rev-parse", "main"]).trim().to_owned();

    // Cut at the limit, with the total; `path` narrows it.
    let t = get(&w, &task, "/work-orders/1/tree");
    assert_eq!(
        t,
        json!({"ref": "main", "commit": main, "scope": ["apps/web/**", "libs/*.rs"],
               "paths": ["apps/web/AGENTS.md", "apps/web/package.json"],
               "total": 6, "cut": true})
    );
    let t = get(&w, &task, "/work-orders/1/tree?path=apps/web/src");
    assert_eq!(
        t["paths"],
        json!(["apps/web/src/CLAUDE.md", "apps/web/src/main.ts"])
    );
    assert_eq!((t["total"].as_u64(), &t["cut"]), (Some(3), &json!(true)));
    let t = get(&w, &task, "/work-orders/1/tree?path=libs");
    assert_eq!(t["paths"], json!(["libs/util.rs"]));
    assert_eq!(t["cut"], false);
    // Folders that aren't there, refs that aren't, are not found.
    for path in [
        "/work-orders/1/tree?path=nope",
        "/work-orders/1/tree?path=README",
        "/work-orders/1/tree?ref=nope",
    ] {
        assert_eq!(w.api(&task, "GET", path, None).status, 404, "{path}");
    }
    // The bot's claim token reads the order, not the repository's files.
    assert_eq!(w.api(&claimer, "GET", "/work-orders/1", None).status, 200);
    assert_eq!(
        w.api(&claimer, "GET", "/work-orders/1/tree", None).status,
        403
    );

    // The iteration, asked for it: the head's scoped tree, with the cut
    // listed in `omitted`; absent without the parameter.
    let url = url_with(&w, &task);
    git.ok(p, &["switch", "-q", "-c", "wo/1/lib"]);
    write(p, "libs/more.rs", b"more\n");
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "More"]);
    git.ok(p, &["push", "-q", &url, "wo/1/lib"]);
    let head = git.ok(p, &["rev-parse", "HEAD"]).trim().to_owned();
    let r = w.api(
        &task,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "wo/1/lib", "title": "More"})),
    );
    let n = r.json()["number"].as_i64().unwrap();
    wait_revisions(&w, n, 1);
    let it = get(&w, &task, &format!("/merge-requests/{n}/iteration"));
    assert!(it.get("scope_tree").is_none(), "{it}");
    let it = get(
        &w,
        &task,
        &format!("/merge-requests/{n}/iteration?scope_tree=true"),
    );
    let tree = get(&w, &task, &format!("/work-orders/1/tree?ref={head}"));
    assert_eq!(it["scope_tree"], tree);
    assert_eq!(tree["total"], 7);
    assert_eq!(
        it["omitted"],
        json!([{"section": "scope_tree", "returned": 2, "total": 7, "reason": "limit",
                "next": format!("/api/v1/repos/alice/demo/work-orders/1/tree?ref={head}")}])
    );
    // A merge request of no order has none.
    git.ok(p, &["switch", "-q", "-c", "topic", "main"]);
    write(p, "README", b"topic\n");
    git.ok(p, &["commit", "-q", "-am", "Topic"]);
    git.ok(p, &["push", "-q", &w.s.url(&DEMO), "topic"]);
    let r = w.api(
        &w.alice,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "title": "Topic"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let other = r.json()["number"].as_i64().unwrap();
    wait_revisions(&w, other, 1);
    let it = get(
        &w,
        &w.alice,
        &format!("/merge-requests/{other}/iteration?scope_tree=true"),
    );
    assert_eq!(it["scope_tree"], Value::Null, "{it}");

    // MCP serves the same.
    let r = w.s.client().api_with(
        "POST",
        "/api/mcp",
        Some(&task),
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "get_work_order_tree",
                                "arguments": {"ns": "alice", "repo": "demo", "number": 1}}})),
        &[
            ("accept", "application/json, text/event-stream"),
            ("mcp-protocol-version", "2025-11-25"),
        ],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["result"]["structuredContent"],
        get(&w, &task, "/work-orders/1/tree")
    );
}

#[test]
fn conf_agent_24_sparse_commands_select_the_scope_for_git_and_jj() {
    let w = World::start();
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    monorepo(&w, &git, p);
    let (_, task) = order(&w, json!({"scope": ["apps/web/**", "libs/*.rs"]}));
    let sparse = get(&w, &task, "/work-orders/1")["sparse_checkout"].clone();
    assert_eq!(sparse["directories"], json!(["apps/web", "libs"]));
    let url = w.s.url(&DEMO);
    let files = |root: &Path| {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().into_owned();
                if d == root && (name == ".git" || name == ".jj") {
                    continue;
                }
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                } else {
                    let rel = e.path().strip_prefix(root).unwrap().to_owned();
                    out.push(rel.to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    };

    // Git's cone mode: the directories, plus the files directly in the
    // root and in the folders on the way (so the instruction files there).
    let c = dir.path().join("git-checkout");
    git.ok(p, &["clone", "-q", &url, c.to_str().unwrap()]);
    let out = std::process::Command::new("sh")
        .args(["-c", sparse["git"].as_str().unwrap()])
        .current_dir(&c)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        files(&c),
        [
            "AGENTS.md",
            "README",
            "apps/AGENTS.md",
            "apps/web/AGENTS.md",
            "apps/web/package.json",
            "apps/web/src/CLAUDE.md",
            "apps/web/src/main.ts",
            "apps/web/src/view.ts",
            "libs/AGENTS.md",
            "libs/util.rs",
        ]
    );

    // jj, every pinned version: exactly the directories.
    for (version, bin) in jj_binaries() {
        let jj = Jj::new(&version, &bin);
        let j = dir.path().join(format!("jj-{version}"));
        jj.ok(dir.path(), &["git", "clone", &url, j.to_str().unwrap()]);
        jj.sh(&j, sparse["jj"].as_str().unwrap());
        assert_eq!(
            files(&j),
            [
                "apps/web/AGENTS.md",
                "apps/web/package.json",
                "apps/web/src/CLAUDE.md",
                "apps/web/src/main.ts",
                "apps/web/src/view.ts",
                "libs/AGENTS.md",
                "libs/util.rs",
            ],
            "{version}"
        );
    }
}
