// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starts a `slath serve` with a fresh database and data directory for the
//! browser tests, seeds test accounts and a repository, prints
//! `SLATH_E2E_URL=<base url>`, and runs until stdin closes (the Playwright
//! launcher holds the pipe open).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use slath_tests::ci_runner::{CiRunner, step};
use slath_tests::server::{DEMO, GitClient, Instance, PASSWORD, TestServer};

/// The Playwright projects (tests/e2e/playwright.config.ts): each gets its
/// own branch to open a merge request from, so parallel runs don't collide.
const PROJECTS: [&str; 12] = [
    "chromium-light-desktop",
    "chromium-dark-desktop",
    "chromium-light-touch",
    "chromium-dark-touch",
    "firefox-light-desktop",
    "firefox-dark-desktop",
    "firefox-light-touch",
    "firefox-dark-touch",
    "webkit-light-desktop",
    "webkit-dark-desktop",
    "webkit-light-touch",
    "webkit-dark-touch",
];

/// Branch `diffs`: a commit with 26 changed files (more than load with the
/// page), a generated one, and one that only changes indentation.
fn seed_diffs(git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "diffs", "main"]);
    std::fs::write(w.join("ws.txt"), "alpha\nbeta\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add ws.txt"]);
    std::fs::write(w.join("ws.txt"), "  alpha\n  beta\n").unwrap();
    std::fs::write(w.join(".gitattributes"), "gen.txt linguist-generated\n").unwrap();
    std::fs::write(w.join("gen.txt"), "generated output\n").unwrap();
    for i in 0..23 {
        std::fs::write(w.join(format!("f{i:02}.txt")), format!("file {i}\n")).unwrap();
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Change many files"]);
    git.ok(w, &["push", "-q", url, "diffs"]);
    git.ok(w, &["switch", "-q", "main"]);
}

/// Branch `expand`: a commit that edits lines 10 and 50 of a 60-line file,
/// so hidden lines lie above, between, and below its hunks.
fn seed_expand(git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "expand", "main"]);
    let lines = |edit: bool| -> String {
        (1..=60)
            .map(|i| match (edit, i) {
                (true, 10 | 50) => format!("line {i}, edited\n"),
                _ => format!("line {i}\n"),
            })
            .collect()
    };
    std::fs::write(w.join("long.txt"), lines(false)).unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add long.txt"]);
    std::fs::write(w.join("long.txt"), lines(true)).unwrap();
    git.ok(w, &["commit", "-qam", "Edit long.txt"]);
    git.ok(w, &["push", "-q", url, "expand"]);
    git.ok(w, &["switch", "-q", "main"]);
}

/// Branches `e2e/<project>` to open merge requests from, the merge request
/// "Review fixture" from `review` with two revisions, and `pushed`, which
/// no test opens a merge request from (the "Recently pushed" banner).
fn seed_merge_requests(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    // One push for all of them (every push runs the server's hooks).
    let branches: Vec<String> = PROJECTS.iter().map(|p| format!("e2e/{p}")).collect();
    for (p, branch) in PROJECTS.iter().zip(&branches) {
        git.ok(w, &["switch", "-q", "-c", branch, "main"]);
        std::fs::write(w.join(format!("{p}.md")), format!("# Notes for {p}\n")).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", &format!("Add notes for {p}")]);
    }
    let mut push = vec!["push", "-q", url];
    push.extend(branches.iter().map(String::as_str));
    git.ok(w, &push);
    git.ok(w, &["switch", "-q", "-c", "review", "main"]);
    std::fs::write(w.join("review.md"), "First draft.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add review notes"]);
    git.ok(w, &["push", "-q", url, "review"]);
    let mut alice = server.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "e2e", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({
            "source_branch": "review",
            "title": "Review fixture",
            "description": "Two revisions for the timeline tests.",
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    std::fs::write(w.join("review.md"), "Second draft.\n").unwrap();
    git.ok(w, &["commit", "-qam", "Revise review notes"]);
    git.ok(w, &["push", "-q", url, "review"]);
    // The second revision is recorded by a background job.
    let path = format!("/api/v1/repos/alice/demo/merge-requests/{n}");
    let start = std::time::Instant::now();
    while api.api("GET", &path, Some(&token), None).json()["revisions"] != 2 {
        assert!(
            start.elapsed().as_secs() < 60,
            "no second revision\n{}",
            server.log()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    // A thread on the second revision's line 1 of review.md.
    let r = api.api(
        "POST",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/threads"),
        Some(&token),
        Some(&serde_json::json!({"body": "Is this the final wording?", "path": "review.md", "line_start": 1})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    // A suggestion on the same line (never applied by the tests).
    let r = api.api(
        "POST",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/threads"),
        Some(&token),
        Some(&serde_json::json!({"body": "Shorter:\n\n```suggestion\nSecond.\n```", "path": "review.md", "line_start": 1})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    // A finding on the same line, reported by the bot e2e-lint.
    let (ok, out, err) = server.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "alice",
            "--name",
            "e2e-lint",
            "--token-scopes",
            "repo:read,statuses:write",
            "--repo",
            "alice/demo",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    let bot: serde_json::Value = serde_json::from_str(&out).unwrap();
    let r = api.api(
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/e2e-lint",
        Some(&token),
        Some(&serde_json::json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let head = git.ok(w, &["rev-parse", "HEAD"]).trim().to_owned();
    let r = api.api(
        "POST",
        &format!("/api/v1/repos/alice/demo/statuses/{head}"),
        bot["token"].as_str(),
        Some(
            &serde_json::json!({"state": "failure", "context": "lint", "annotations": [
                {"path": "review.md", "line_start": 1, "severity": "warning", "category": "docs",
                 "message": "Say what changed in the draft.\nKeep it to one line."}
            ]}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    // A finding reported late on the first revision's head: left
    // unresolved there, it's stale.
    let first = git.ok(w, &["rev-parse", "HEAD~1"]).trim().to_owned();
    let r = api.api(
        "POST",
        &format!("/api/v1/repos/alice/demo/statuses/{first}"),
        bot["token"].as_str(),
        Some(
            &serde_json::json!({"state": "failure", "context": "spelling", "annotations": [
                {"path": "review.md", "line_start": 1, "severity": "notice", "category": "docs",
                 "message": "Draft is spelled correctly, but check the rest."}
            ]}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    // "Agent fixture": a bot's merge request with three iterations, left
    // iterating (no test marks it ready).
    let (ok, out, err) = server.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "alice",
            "--name",
            "e2e-agent",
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
    let agent: serde_json::Value = serde_json::from_str(&out).unwrap();
    let agent_token = agent["token"].as_str().unwrap().to_owned();
    let r = api.api(
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/e2e-agent",
        Some(&token),
        Some(&serde_json::json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let agent_url = format!("http://git:{agent_token}@{}/alice/demo.git", server.addr);
    git.ok(w, &["switch", "-q", "-c", "agent", "main"]);
    let mut agent_mr = None;
    for (k, text) in [
        (1, "First try.\n"),
        (2, "Second try.\n"),
        (3, "Third try.\n"),
    ] {
        std::fs::write(w.join("agent-notes.txt"), text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", &format!("Agent iteration {k}")]);
        git.ok(w, &["push", "-q", &agent_url, "agent"]);
        let n = *agent_mr.get_or_insert_with(|| {
            let r = api.api(
                "POST",
                "/api/v1/repos/alice/demo/merge-requests",
                Some(&agent_token),
                Some(&serde_json::json!({"source_branch": "agent", "title": "Agent fixture"})),
            );
            assert_eq!(r.status, 201, "{}", r.body);
            r.json()["number"].as_i64().unwrap()
        });
        let path = format!("/api/v1/repos/alice/demo/merge-requests/{n}");
        let start = std::time::Instant::now();
        while api.api("GET", &path, Some(&token), None).json()["revisions"] != k {
            assert!(
                start.elapsed().as_secs() < 60,
                "no revision {k}\n{}",
                server.log()
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    // On it, alice's question, which the bot marked addressed.
    let n = agent_mr.unwrap();
    let r = api.api(
        "POST",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/threads"),
        Some(&token),
        Some(&serde_json::json!({"body": "Does this cover the second case?", "path": "agent-notes.txt", "line_start": 1})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let thread = r.json()["id"].as_str().unwrap().to_owned();
    let r = api.api(
        "PUT",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/threads/{thread}/addressed"),
        Some(&agent_token),
        None,
    );
    assert_eq!(r.status, 204, "{}", r.body);
    // The bot's record of how it worked, with a transcript, on the change.
    let r = api.api(
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(&token),
        Some(&serde_json::json!({"context_detail": "full"})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let stack = api.api(
        "GET",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/stack"),
        Some(&token),
        None,
    );
    let change = stack.json()["entries"][0]["change_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/context-records",
        Some(&agent_token),
        Some(&serde_json::json!({
            "schema": "slath-context/1",
            "agent": {"name": "fixture-agent", "model": "demo-model", "tool": "demo-cli"},
            "initiated_by": "alice",
            "summary": {
                "intent": "Write the agent notes.",
                "outcome": "Three tries;\nthe third one reads well.",
                "open_items": ["Ask alice about the second case"]
            },
            "transcript": [
                {"kind": "prompt", "text": "Write notes for the agent fixture."},
                {"kind": "tool_call", "text": "write agent-notes.txt", "tool": "editor"},
                {"kind": "response", "text": "Done after three tries."}
            ],
            "binding": {"merge_request": n, "change": change}
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    // An earlier record alice deleted: its tombstone in the panel.
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/context-records",
        Some(&agent_token),
        Some(&serde_json::json!({
            "schema": "slath-context/1",
            "agent": {"name": "fixture-agent"},
            "summary": {"intent": "A first try, deleted."},
            "binding": {"merge_request": n}
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let id = r.json()["id"].as_str().unwrap_or_default().to_owned();
    let r = api.api(
        "DELETE",
        &format!("/api/v1/repos/alice/demo/context-records/{id}"),
        Some(&token),
        None,
    );
    assert_eq!(r.status, 204, "{}", r.body);
    // Pushed last, so the "Recently pushed" banner always shows it.
    git.ok(w, &["switch", "-q", "-c", "pushed", "main"]);
    std::fs::write(w.join("pushed.md"), "Pushed last.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add a pushed note"]);
    git.ok(w, &["push", "-q", url, "pushed"]);
    git.ok(w, &["switch", "-q", "main"]);
}

/// The jj binary to seed jj-made stacks with: the first of
/// `$SLATH_TEST_JJ`, else the newest `scripts/install-jj.sh` installed.
fn jj_binary() -> PathBuf {
    if let Some(list) = std::env::var_os("SLATH_TEST_JJ")
        && let Some(first) = std::env::split_paths(&list).next()
    {
        return first;
    }
    let dir = std::env::var_os("SLATH_TOOLS_DIR").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/slath/tools"),
        PathBuf::from,
    );
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = name.strip_prefix("jj-")?;
            let key = v.split('.').map(|n| n.parse().unwrap_or(0)).collect();
            let bin = e.path().join("bin/jj");
            bin.is_file().then_some((key, bin))
        })
        .collect();
    found.sort();
    found
        .pop()
        .map(|(_, b)| b)
        .expect("no jj for the browser tests' jj-made stacks: run `just tools`")
}

/// A jj "machine" with its own configuration.
struct Jj {
    bin: PathBuf,
    home: tempfile::TempDir,
}

impl Jj {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("jj.toml"),
            // The Git client's identity, so the stacks differ only by tool.
            "[user]\nname = \"Test\"\nemail = \"test@example.org\"\n[ui]\npaginate = \"never\"\n",
        )
        .unwrap();
        Self {
            bin: jj_binary(),
            home,
        }
    }

    fn ok(&self, cwd: &Path, args: &[&str]) {
        let out = Command::new(&self.bin)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home.path())
            .env("JJ_CONFIG", self.home.path().join("jj.toml"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "jj {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// For each project, a stack of two changes made with Git
/// (`ux/<project>/git`), with jj (`…/jj`), and mixed (`…/mixed`: a Git
/// commit under a jj change), and a stack of five Git changes
/// (`stack/<project>`) and one of three (`land/<project>`), with no merge
/// request yet; and
/// `ux/<project>/conflict`, which conflicts with `main`.
///
/// The commits are made first and pushed together: one Git push for all
/// branches and `main`, then one jj push. Every push runs the server's
/// hooks, so a push per branch took most of the seeding time.
fn seed_stacks(git: &GitClient, w: &Path, url: &str) {
    let files =
        |p: &str, kind: &str| (format!("ux-{p}-{kind}-a.md"), format!("ux-{p}-{kind}-b.md"));
    let mut branches = Vec::new();
    for p in PROJECTS {
        // With Git.
        let (a, b) = files(p, "git");
        branches.push(format!("ux/{p}/git"));
        git.ok(w, &["switch", "-q", "-c", &format!("ux/{p}/git"), "main"]);
        std::fs::write(w.join(&a), "Alpha\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", "Add alpha"]);
        std::fs::write(w.join(&b), "Beta\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", "Add beta"]);
        // Mixed: alpha with Git here, beta with jj on top (below).
        let (a, _) = files(p, "mixed");
        let branch = format!("ux/{p}/mixed");
        git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
        std::fs::write(w.join(&a), "Alpha\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", "Add alpha"]);
        branches.push(branch);
        // A stack of five changes, for moving through a stack.
        git.ok(w, &["switch", "-q", "-c", &format!("stack/{p}"), "main"]);
        for i in 1..=5 {
            std::fs::write(w.join(format!("stack-{p}-{i}.md")), format!("Step {i}\n")).unwrap();
            git.ok(w, &["add", "-A"]);
            git.ok(w, &["commit", "-q", "-m", &format!("Step {i}")]);
        }
        branches.push(format!("stack/{p}"));
        // A stack of three changes, for landing part of it.
        git.ok(w, &["switch", "-q", "-c", &format!("land/{p}"), "main"]);
        for i in 1..=3 {
            std::fs::write(w.join(format!("land-{p}-{i}.md")), format!("Part {i}\n")).unwrap();
            git.ok(w, &["add", "-A"]);
            git.ok(w, &["commit", "-q", "-m", &format!("Part {i}")]);
        }
        branches.push(format!("land/{p}"));
        // A target and a branch for merging alone under the one-maintainer
        // policy, which protects only that target.
        git.ok(
            w,
            &["switch", "-q", "-c", &format!("solo/{p}/main"), "main"],
        );
        branches.push(format!("solo/{p}/main"));
        git.ok(w, &["switch", "-q", "-c", &format!("solo/{p}/topic")]);
        std::fs::write(w.join(format!("solo-{p}.md")), "alone\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", "Change it alone"]);
        branches.push(format!("solo/{p}/topic"));
        // Two branches for merge requests that are linked to land together.
        for part in ["lib", "app", "keys-lib", "keys-app"] {
            let branch = format!("linked/{p}/{part}");
            git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
            std::fs::write(w.join(format!("linked-{p}-{part}.md")), format!("{part}\n")).unwrap();
            git.ok(w, &["add", "-A"]);
            git.ok(w, &["commit", "-q", "-m", &format!("Change the {part}")]);
            branches.push(branch);
        }
        // A branch whose file main changes too.
        let shared = format!("ux-{p}-shared.md");
        git.ok(w, &["switch", "-q", "main"]);
        std::fs::write(w.join(&shared), "Base\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", &format!("Add {shared}")]);
        git.ok(w, &["switch", "-q", "-c", &format!("ux/{p}/conflict")]);
        std::fs::write(w.join(&shared), "From the branch\n").unwrap();
        git.ok(w, &["commit", "-qam", "Change it on the branch"]);
        branches.push(format!("ux/{p}/conflict"));
        git.ok(w, &["switch", "-q", "main"]);
        std::fs::write(w.join(&shared), "From main\n").unwrap();
        git.ok(w, &["commit", "-qam", "Change it on main"]);
    }
    branches.push("main".to_owned());
    let mut push = vec!["push", "-q", url];
    push.extend(branches.iter().map(String::as_str));
    git.ok(w, &push);

    // With jj: a stack of its own, and beta on the mixed stacks' Git alpha.
    let jj = Jj::new();
    let j = jj.home.path().join("repo");
    jj.ok(jj.home.path(), &["git", "clone", url, j.to_str().unwrap()]);
    let mut bookmarks = Vec::new();
    for p in PROJECTS {
        let (a, b) = files(p, "jj");
        let branch = format!("ux/{p}/jj");
        jj.ok(&j, &["new", "main@origin", "-m", "Add alpha"]);
        std::fs::write(j.join(&a), "Alpha\n").unwrap();
        jj.ok(&j, &["new", "-m", "Add beta"]);
        std::fs::write(j.join(&b), "Beta\n").unwrap();
        jj.ok(&j, &["bookmark", "create", &branch, "-r", "@"]);
        bookmarks.push(branch);
        let (_, b) = files(p, "mixed");
        let branch = format!("ux/{p}/mixed");
        jj.ok(&j, &["bookmark", "track", &format!("{branch}@origin")]);
        jj.ok(&j, &["new", &branch, "-m", "Add beta"]);
        std::fs::write(j.join(&b), "Beta\n").unwrap();
        jj.ok(&j, &["bookmark", "set", &branch, "-r", "@"]);
        bookmarks.push(branch);
    }
    let mut push = vec!["git", "push"];
    for b in &bookmarks {
        push.extend(["--bookmark", b.as_str()]);
    }
    jj.ok(&j, &push);
}

/// "Outcomes fixture": a merge request whose third revision has a change
/// unchanged, one returned, one new, and one removed.
fn seed_outcomes(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "outcomes", "main"]);
    let mut commits = Vec::new();
    for name in ["alpha", "beta", "gamma"] {
        std::fs::write(w.join(format!("outcomes-{name}.md")), format!("{name}\n")).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", &format!("Add {name}")]);
        commits.push(git.ok(w, &["rev-parse", "HEAD"]).trim().to_owned());
    }
    git.ok(w, &["push", "-q", url, "outcomes"]);
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "outcomes", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "outcomes", "title": "Outcomes fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let mut wait = |k: i64| {
        let start = std::time::Instant::now();
        while api
            .api(
                "GET",
                &format!("/api/v1/repos/alice/demo/merge-requests/{n}"),
                Some(&token),
                None,
            )
            .json()["revisions"]
            != k
        {
            assert!(start.elapsed().as_secs() < 30, "no revision {k}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    wait(1);
    // Revision 2 drops beta; revision 3 brings it back, drops gamma, and
    // adds delta.
    git.ok(w, &["reset", "-q", "--hard", &commits[0]]);
    git.ok(w, &["cherry-pick", &commits[2]]);
    git.ok(w, &["push", "-q", "--force", url, "outcomes"]);
    wait(2);
    git.ok(w, &["reset", "-q", "--hard", &commits[1]]);
    std::fs::write(w.join("outcomes-delta.md"), "delta\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add delta"]);
    git.ok(w, &["push", "-q", "--force", url, "outcomes"]);
    wait(3);
    git.ok(w, &["switch", "-q", "main"]);
}

/// `brief/<project>`: a branch per project to open a merge request from
/// and write a brief, without one yet; `mrbrief/<project>` the same with
/// two changes, for the merge request's own brief; `briefimg/<project>`
/// one change for a brief with images (before the "Recently pushed"
/// branch, which must be the newest without a merge request).
fn seed_brief_branches(git: &GitClient, w: &Path, url: &str) {
    // One push for all of them keeps the server's start quick.
    let mut push = vec!["push".to_owned(), "-q".to_owned(), url.to_owned()];
    for p in PROJECTS {
        let branch = format!("brief/{p}");
        git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
        std::fs::write(w.join(format!("brief-{p}.md")), "Briefed\n").unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(
            w,
            &["commit", "-q", "-m", &format!("Add a briefed note for {p}")],
        );
        push.push(branch);
        let branch = format!("mrbrief/{p}");
        git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
        for step in ["one", "two"] {
            std::fs::write(w.join(format!("mrbrief-{p}-{step}.md")), "Step\n").unwrap();
            git.ok(w, &["add", "-A"]);
            git.ok(
                w,
                &["commit", "-q", "-m", &format!("Brief step {step} for {p}")],
            );
        }
        push.push(branch);
        let branch = format!("briefimg/{p}");
        git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
        std::fs::write(
            w.join(format!("briefimg-{p}.css")),
            "a { text-decoration: underline; }\n",
        )
        .unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(
            w,
            &["commit", "-q", "-m", &format!("Underline links for {p}")],
        );
        push.push(branch);
    }
    git.ok(w, &push.iter().map(String::as_str).collect::<Vec<_>>());
    git.ok(w, &["switch", "-q", "main"]);
}

/// "Description fixture": a merge request of one change whose second
/// version rewords its description.
fn seed_description(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "described", "main"]);
    std::fs::write(w.join("described.md"), "Described\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(
        w,
        &[
            "commit",
            "-q",
            "-m",
            "Add notes\n\nA first body.\nKept as it is.",
        ],
    );
    git.ok(w, &["push", "-q", url, "described"]);
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "described", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "described", "title": "Description fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let path = format!("/api/v1/repos/alice/demo/merge-requests/{n}");
    let mut wait = |k: i64| {
        let start = std::time::Instant::now();
        while api.api("GET", &path, Some(&token), None).json()["revisions"] != k {
            assert!(start.elapsed().as_secs() < 30, "no revision {k}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    wait(1);
    git.ok(
        w,
        &[
            "commit",
            "-q",
            "--amend",
            "-m",
            "Add notes, reworded\n\nKept as it is.\nA second body.",
        ],
    );
    git.ok(w, &["push", "-q", "--force", url, "described"]);
    wait(2);
    git.ok(w, &["switch", "-q", "main"]);
}

/// "Moved lines fixture": a merge request whose second version has the
/// same lines in another place, where the patch can't show it, on another
/// parent.
fn seed_moved_lines(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    let commit = |file: &str, text: &str, subject: &str| {
        std::fs::write(w.join(file), text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", subject]);
    };
    let roles = |guest: &str, admin: &str| {
        let role = |extra: &str| {
            format!("  - read\n  - comment\n  - react\n{extra}  - open\n  - close\n  - label\n")
        };
        format!("{}{}", role(guest), role(admin))
    };
    git.ok(w, &["switch", "-q", "-c", "moved-lines", "main"]);
    commit("roles.yml", &roles("", ""), "List the roles");
    let below = git.ok(w, &["rev-parse", "HEAD"]).trim().to_owned();
    commit("roles.yml", &roles("", "  - delete\n"), "Allow deleting");
    git.ok(w, &["push", "-q", url, "moved-lines"]);
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "moved lines", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "moved-lines", "title": "Moved lines fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let path = format!("/api/v1/repos/alice/demo/merge-requests/{n}");
    let mut wait = |k: i64| {
        let start = std::time::Instant::now();
        while api.api("GET", &path, Some(&token), None).json()["revisions"] != k {
            assert!(start.elapsed().as_secs() < 30, "no revision {k}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    wait(1);
    git.ok(w, &["reset", "-q", "--hard", &below]);
    commit("roles.md", "# Roles\n", "Describe the roles");
    commit("roles.yml", &roles("  - delete\n", ""), "Allow deleting");
    git.ok(w, &["push", "-q", "--force", url, "moved-lines"]);
    wait(2);
    git.ok(w, &["switch", "-q", "main"]);
}

/// "Change source fixture": a merge request that pushing the change
/// source `push-kxqzlmnopqrs` opened, as `jj git push --change` would.
fn seed_change_source(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "change source", &["repo:write", "mrs:write"]);
    let url = url.replace(&server.token, &token);
    git.ok(w, &["switch", "-q", "-c", "change-source", "main"]);
    std::fs::write(w.join("change-source.md"), "pushed as a change\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Change source fixture"]);
    git.ok(
        w,
        &["push", "-q", &url, "HEAD:refs/heads/push-kxqzlmnopqrs"],
    );
    git.ok(w, &["switch", "-q", "main"]);
}

/// "jj conflict fixture": a merge request of three changes made by jj,
/// the second with a conflict that the third inherits. jj refuses to push
/// conflicts, so Git pushes them from jj's store.
fn seed_jj_conflict(server: &TestServer, git: &GitClient, url: &str) {
    let jj = Jj::new();
    let j = jj.home.path().join("conflict");
    jj.ok(jj.home.path(), &["git", "clone", url, j.to_str().unwrap()]);
    jj.ok(&j, &["new", "main@origin", "-m", "Add kappa"]);
    std::fs::write(j.join("conflict-kappa.md"), "kappa\n").unwrap();
    jj.ok(&j, &["new", "-m", "Conflict base"]);
    std::fs::write(j.join("conflict-shared.md"), "one\n").unwrap();
    jj.ok(&j, &["new", "-m", "Change shared"]);
    std::fs::write(j.join("conflict-shared.md"), "two\n").unwrap();
    jj.ok(&j, &["new", "-m", "Add top"]);
    std::fs::write(j.join("conflict-top.md"), "top\n").unwrap();
    // Abandoning the base leaves the edit of a file that isn't there.
    jj.ok(&j, &["abandon", "description(substring:\"Conflict base\")"]);
    jj.ok(&j, &["bookmark", "create", "jj-conflict", "-r", "@"]);
    let store = if j.join(".git").is_dir() {
        j.join(".git")
    } else {
        j.join(".jj/repo/store/git")
    };
    git.ok(&store, &["push", "-q", url, "jj-conflict"]);
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "conflict", &["repo:write", "mrs:write"]);
    let r = server.client().api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "jj-conflict", "title": "jj conflict fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
}

/// "Performance fixture": a merge request with 50 changed files and 200
/// comments, for the conversation tab's time budget.
fn seed_performance(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "perf", "main"]);
    for i in 0..50 {
        std::fs::write(
            w.join(format!("perf-{i:02}.txt")),
            format!("line {i}\n").repeat(20),
        )
        .unwrap();
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Change fifty files"]);
    git.ok(w, &["push", "-q", url, "perf"]);
    git.ok(w, &["switch", "-q", "main"]);
    let mut alice = server.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "perf", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "perf", "title": "Performance fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    for i in 0..200 {
        let r = api.api(
            "POST",
            &format!("/api/v1/repos/alice/demo/merge-requests/{n}/comments"),
            Some(&token),
            Some(&serde_json::json!({"body": format!("Comment {i}: looks fine, with `code` and a [link](#x).")})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
    }
}

/// alice/contrib (public), with the merge request "Outside fixture" from
/// `e2e-outsider`'s fork: content trust withholds it from task tokens, so
/// delegating it asks to let the bot read everything. `e2e-agent` has
/// write access there too.
fn seed_outside_contribution(server: &TestServer, git: &GitClient) {
    let mut api = server.client();
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "contrib", &["repo:write", "mrs:write"]);
    let r = api.api(
        "POST",
        "/api/v1/repos",
        Some(&token),
        Some(&serde_json::json!({"namespace": "alice", "name": "contrib", "visibility": "public"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = api.api(
        "PUT",
        "/api/v1/repos/alice/contrib/collaborators/e2e-agent",
        Some(&token),
        Some(&serde_json::json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = |token: &str, repo: &str| format!("http://git:{token}@{}/{repo}.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README.md"), "# Contrib\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Initial commit"]);
    git.ok(w, &["push", "-q", &url(&token, "alice/contrib"), "main"]);
    server.create_user("e2e-outsider", PASSWORD, false);
    // Somebody who has nothing yet: nobody signs in as them to do anything.
    server.create_user("e2e-newcomer", PASSWORD, false);
    let mut outsider = server.login("e2e-outsider", PASSWORD);
    let theirs =
        slath_tests::http::create_token(&mut outsider, "fork", &["repo:write", "mrs:write"]);
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/contrib/forks",
        Some(&theirs),
        Some(&serde_json::json!({"namespace": "e2e-outsider"})),
    );
    assert_eq!(r.status, 202, "{}", r.body);
    let start = std::time::Instant::now();
    while api
        .api(
            "GET",
            "/api/v1/repos/e2e-outsider/contrib/fork",
            Some(&theirs),
            None,
        )
        .json()["state"]
        != "done"
    {
        assert!(start.elapsed().as_secs() < 60, "no fork\n{}", server.log());
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    git.ok(w, &["switch", "-q", "-c", "outside"]);
    std::fs::write(w.join("outside.md"), "A contribution.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add a contribution"]);
    git.ok(
        w,
        &[
            "push",
            "-q",
            &url(&theirs, "e2e-outsider/contrib"),
            "outside",
        ],
    );
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/contrib/merge-requests",
        Some(&theirs),
        Some(
            &serde_json::json!({"source_repo": "e2e-outsider/contrib", "source_branch": "outside",
                                 "title": "Outside fixture"}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
}

/// alice/open-door (public), where a member looks at merge requests from
/// outside first, and `e2e-passerby`'s fork of it with a branch for each
/// project of the browser tests, `for-<project>`.
fn seed_triage(server: &TestServer, git: &GitClient) {
    server.create_user("e2e-passerby", PASSWORD, false);
    let mut api = server.client();
    let token_of = |user: &str| {
        let mut c = server.login(user, PASSWORD);
        slath_tests::http::create_token(&mut c, "triage", &["repo:write", "mrs:write"])
    };
    let (alice, passerby) = (token_of("alice"), token_of("e2e-passerby"));
    let mut call = |method: &str, path: &str, token: &str, body: Option<serde_json::Value>| {
        let r = api.api(method, path, Some(token), body.as_ref());
        assert!(r.status < 300, "{path}: {}", r.body);
        r
    };
    let new =
        serde_json::json!({"namespace": "alice", "name": "open-door", "visibility": "public"});
    call("POST", "/api/v1/repos", &alice, Some(new));
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = |token: &str, repo: &str| format!("http://git:{token}@{}/{repo}.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README.md"), "# Open door\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Initial commit"]);
    git.ok(w, &["push", "-q", &url(&alice, "alice/open-door"), "main"]);
    let settings = serde_json::json!({"outside_merge_requests": "triage"});
    let repo = "/api/v1/repos/alice/open-door";
    call("PATCH", repo, &alice, Some(settings));
    let fork = serde_json::json!({"namespace": "e2e-passerby"});
    call("POST", &format!("{repo}/forks"), &passerby, Some(fork));
    let start = std::time::Instant::now();
    let state = "/api/v1/repos/e2e-passerby/open-door/fork";
    while call("GET", state, &passerby, None).json()["state"] != "done" {
        assert!(start.elapsed().as_secs() < 60, "no fork\n{}", server.log());
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let mut branches = Vec::new();
    for engine in ["chromium", "firefox", "webkit"] {
        for scheme in ["light", "dark"] {
            for device in ["desktop", "touch"] {
                let branch = format!("for-{engine}-{scheme}-{device}");
                git.ok(w, &["switch", "-q", "-c", &branch, "main"]);
                std::fs::write(w.join("idea.md"), format!("An idea for {branch}.\n")).unwrap();
                git.ok(w, &["add", "-A"]);
                git.ok(w, &["commit", "-q", "-m", "Add an idea"]);
                branches.push(branch);
            }
        }
    }
    let to = url(&passerby, "e2e-passerby/open-door");
    let mut push = vec!["push", "-q", to.as_str()];
    push.extend(branches.iter().map(String::as_str));
    git.ok(w, &push);
}

/// "Consent fixture": a merge request to alice/contrib from the private
/// e2e-org/contrib that `e2e-outsider` opened and agreed to publish. They
/// lost access since, so what alice pushed there isn't taken over.
fn seed_ended_consent(server: &TestServer, git: &GitClient) {
    let mut api = server.client();
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "consent", &["repo:write", "mrs:write"]);
    let mut outsider = server.login("e2e-outsider", PASSWORD);
    let theirs =
        slath_tests::http::create_token(&mut outsider, "consent", &["repo:write", "mrs:write"]);
    let mut call = |method: &str, path: &str, token: &str, body: Option<serde_json::Value>| {
        let path = format!("/api/v1/repos/{path}");
        let r = api.api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{path}: {}", r.body);
        r
    };
    let fork = serde_json::json!({"namespace": "e2e-org", "visibility": "private"});
    call("POST", "alice/contrib/forks", &token, Some(fork));
    let start = std::time::Instant::now();
    while call("GET", "e2e-org/contrib/fork", &token, None).json()["state"] != "done" {
        assert!(start.elapsed().as_secs() < 60, "no fork\n{}", server.log());
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let person = "e2e-org/contrib/collaborators/e2e-outsider";
    let role = serde_json::json!({"role": "write"});
    call("PUT", person, &token, Some(role));
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = |token: &str| format!("http://git:{token}@{}/e2e-org/contrib.git", server.addr);
    git.ok(w, &["clone", "-q", &url(&token), "."]);
    git.ok(w, &["switch", "-q", "-c", "consent"]);
    let push = |subject: &str, token: &str| {
        std::fs::write(w.join("consent.md"), format!("{subject}\n")).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", subject]);
        git.ok(w, &["push", "-q", &url(token), "consent"]);
    };
    push("Add what may be read by everyone", &theirs);
    let mr = serde_json::json!({"source_repo": "e2e-org/contrib", "source_branch": "consent",
                                "title": "Consent fixture", "publish_source": true});
    call("POST", "alice/contrib/merge-requests", &theirs, Some(mr));
    call("DELETE", person, &token, None);
    push("Hidden from the target", &token);
}

/// The private repository alice/mono: a Cargo workspace with two members,
/// one renamed and described in `.slath/projects.toml`, an owner file, and
/// a required check per project, for the Projects pages and conditional
/// checks, and a folder of 3,000 files for the tree view's page budget. Its own work tree, so alice/demo's stays as it
/// is.
fn seed_projects(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    assert_eq!(
        slath_tests::http::create_repo(&mut alice, "alice", "mono", "private").status,
        303
    );
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    for (path, text) in [
        (
            ".slath/projects.toml",
            "[engine]\nroot = \"crates/core\"\n\
             description = \"The parser and the evaluator. Keep it free of IO.\"\n\n\
             [web]\nroot = \"apps/web\"\ndescription = \"The web front end.\"\n",
        ),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/core/Cargo.toml", "[package]\nname = \"core\"\n"),
        ("crates/core/src/lib.rs", "pub fn parse() {}\n"),
        (
            "crates/core/README.md",
            "# Engine\n\nParses and evaluates expressions.\n",
        ),
        ("crates/cli/Cargo.toml", "[package]\nname = \"cli\"\n"),
        ("crates/cli/src/main.rs", "fn main() {}\n"),
        ("apps/web/index.html", "<!doctype html>\n"),
        ("OWNERS.toml", "owners = [\"alice\"]\n"),
        (
            "docs/README.rst",
            "Documentation\n=============\n\nStart with the `guide <guide.rst>`_.\n",
        ),
        (
            "docs/guide.rst",
            "Guide\n=====\n\nHow the *engine* evaluates expressions.\n\n.. note::\n\n   \
             Keep it free of IO.\n\n.. code-block:: rust\n\n   pub fn eval() {}\n\n\
             Call ``eval()`` once per expression.\n",
        ),
        (
            "docs/flows.md",
            "# Flows\n\nHow a request moves through the engine.\n\n```mermaid\nflowchart LR\n  \
             accTitle: Request flow\n  accDescr: A request is parsed, evaluated, and answered\n  \
             request[Request] --> parse[Parse] --> eval[Evaluate] --> answer[Answer]\n```\n\n\
             Every stage of a release, wider than the page:\n\n```mermaid\nflowchart LR\n  \
             accTitle: Release stages\n  \
             plan[Plan the release] --> branch[Cut the branch] --> freeze[Freeze features] --> \
             test[Run the full tests] --> notes[Write the notes] --> tag[Tag the version] --> \
             build[Build the packages] --> sign[Sign the packages] --> publish[Publish them] --> \
             announce[Announce it]\n```\n\nA diagram with a mistake:\n\n```mermaid\nflowchart LR\n  \
             broken -->\n```\n",
        ),
        (
            "docs/usage.md",
            "# Usage\n\nEvaluate an expression:\n\n```rust\n// Errors are values.\n\
             let value: i64 = engine::eval(\"1 + 2\")?;\nassert_eq!(value, 3);\n```\n\n\
             Call `eval` once per expression.\n",
        ),
    ] {
        let p = w.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    // A folder of 3,000 files, for the tree view's page budget.
    let assets = w.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    for i in 0..3000 {
        std::fs::write(
            assets.join(format!("icon-{i:04}.svg")),
            format!("<svg>{i}</svg>\n"),
        )
        .unwrap();
    }
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Start the workspace"]);
    std::fs::write(
        w.join("crates/core/src/lib.rs"),
        "pub fn parse() {}\npub fn eval() {}\n",
    )
    .unwrap();
    git.ok(w, &["commit", "-qam", "Evaluate expressions"]);
    let url = server.url(&slath_tests::server::TestRepo {
        namespace: "alice",
        name: "mono",
    });
    git.ok(w, &["push", "-q", &url, "main"]);
    let token = slath_tests::http::create_token(&mut alice, "mono", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    // Checks for one project each: !1 needs ci/engine, not ci/web.
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/mono/protections",
        Some(&token),
        Some(&serde_json::json!({
            "pattern": "main",
            "required_approvals": 0,
            "required_status_contexts": ["ci/engine", "ci/web"],
            "status_applies_to": {
                "ci/engine": {"projects": ["engine"]},
                "ci/web": {"projects": ["web"]},
            },
        })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    // "Simplify the evaluator" (!1): touches engine.
    git.ok(w, &["switch", "-q", "-c", "simplify"]);
    std::fs::write(
        w.join("crates/core/src/lib.rs"),
        "pub fn parse() {}\npub fn eval() -> i64 { 0 }\n",
    )
    .unwrap();
    git.ok(w, &["commit", "-qam", "Simplify the evaluator"]);
    git.ok(w, &["push", "-q", &url, "simplify"]);
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/mono/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "simplify", "title": "Simplify the evaluator"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let start = std::time::Instant::now();
    while api
        .api(
            "GET",
            "/api/v1/repos/alice/mono/merge-requests/1",
            Some(&token),
            None,
        )
        .json()["revisions"]
        != 1
    {
        assert!(start.elapsed().as_secs() < 30, "no first revision");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// "Facts fixture": a merge request whose one change adds a lockfile with
/// eight packages, an executable script, an agent instruction file with a
/// hidden text-direction override, and agent configuration, for the Facts
/// panel. It runs last, so it leaves the work tree on its branch.
fn seed_facts(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    git.ok(w, &["switch", "-q", "-c", "facts", "main"]);
    let lock: String = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel",
    ]
    .iter()
    .map(|n| format!("[[package]]\nname = \"{n}\"\nversion = \"1.0.0\"\n\n"))
    .collect();
    std::fs::write(w.join("Cargo.lock"), format!("version = 4\n\n{lock}")).unwrap();
    std::fs::write(w.join("run.sh"), "#!/bin/sh\n").unwrap();
    std::fs::write(w.join("AGENTS.md"), "Run the tests\u{202e} first.\n").unwrap();
    std::fs::write(w.join(".mcp.json"), "{\"mcpServers\": {}}\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["update-index", "--chmod=+x", "run.sh"]);
    git.ok(
        w,
        &[
            "commit",
            "-q",
            "-m",
            "Add the lockfile, a script, and instructions",
        ],
    );
    git.ok(w, &["push", "-q", url, "facts"]);
    let mut alice = server.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "facts", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "facts", "title": "Facts fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let path = format!(
        "/api/v1/repos/alice/demo/merge-requests/{}",
        r.json()["number"]
    );
    let start = std::time::Instant::now();
    while api.api("GET", &path, Some(&token), None).json()["revisions"] != 1 {
        assert!(start.elapsed().as_secs() < 30, "no first revision");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// `e2e-org-bot`, a bot of the organization `e2e-org` with write access to
/// alice/demo; its token. Made first: the server learns of bots made by
/// `slath admin` within seconds, so its name shows as a bot's by the
/// time the browser tests run.
fn seed_org_bot(server: &TestServer) -> String {
    let mut alice = server.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(
        &mut alice,
        "org-bot",
        &["repo:write", "mrs:write", "user:write"],
    );
    let mut api = server.client();
    let r = api.api(
        "POST",
        "/api/v1/orgs",
        Some(&token),
        Some(&serde_json::json!({"name": "e2e-org"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let (ok, out, err) = server.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "e2e-org",
            "--name",
            "e2e-org-bot",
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
    let bot: serde_json::Value = serde_json::from_str(&out).unwrap();
    let bot_token = bot["token"].as_str().unwrap().to_owned();
    let r = api.api(
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/e2e-org-bot",
        Some(&token),
        Some(&serde_json::json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    bot_token
}

/// "Org bot fixture": a merge request of `e2e-org-bot`, so nobody is
/// accountable for it. Browser tests only look at it: taking
/// responsibility is left to the API tests, since every project shares
/// it.
fn seed_org_bot_mr(server: &TestServer, git: &GitClient, w: &Path, bot_token: &str) {
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "org-bot-mr", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    // The facts fixture sets run.sh executable only in the index.
    git.ok(
        w,
        &["switch", "-q", "--discard-changes", "-c", "org-bot", "main"],
    );
    std::fs::write(w.join("org-notes.txt"), "From the organization's bot.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add the organization's notes"]);
    let bot_url = format!("http://git:{bot_token}@{}/alice/demo.git", server.addr);
    git.ok(w, &["push", "-q", &bot_url, "org-bot"]);
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(bot_token),
        Some(&serde_json::json!({"source_branch": "org-bot", "title": "Org bot fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let path = format!(
        "/api/v1/repos/alice/demo/merge-requests/{}",
        r.json()["number"]
    );
    let start = std::time::Instant::now();
    while api.api("GET", &path, Some(&token), None).json()["revisions"] != 1 {
        assert!(start.elapsed().as_secs() < 30, "no first revision");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Runs one seeding step and reports its time on stderr, so a slow start
/// of the browser tests shows which step to look at.
/// "Waiting fixture": a merge request waiting on two reviewers, one of
/// them past the last reminder age, for the readiness card's wait chips.
fn seed_waiting(server: &TestServer, git: &GitClient, w: &Path, url: &str) {
    server.create_user("e2e-rhea", PASSWORD, false);
    server.create_user("e2e-sam", PASSWORD, false);
    // Readers, so alice stays the only one with write access (the
    // one-maintainer tests rely on it).
    git.ok(w, &["switch", "-q", "-c", "waiting", "main"]);
    std::fs::write(w.join("waiting.md"), "Waiting.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Add waiting notes"]);
    git.ok(w, &["push", "-q", url, "waiting"]);
    let mut alice = server.login("alice", PASSWORD);
    let token =
        slath_tests::http::create_token(&mut alice, "waiting", &["repo:write", "mrs:write"]);
    let mut api = server.client();
    for who in ["e2e-rhea", "e2e-sam"] {
        let r = api.api(
            "PUT",
            &format!("/api/v1/repos/alice/demo/collaborators/{who}"),
            Some(&token),
            Some(&serde_json::json!({"role": "read"})),
        );
        assert!(r.status < 300, "{}", r.body);
    }
    let r = api.api(
        "POST",
        "/api/v1/repos/alice/demo/merge-requests",
        Some(&token),
        Some(&serde_json::json!({"source_branch": "waiting", "title": "Waiting fixture"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    let r = api.api(
        "PUT",
        &format!("/api/v1/repos/alice/demo/merge-requests/{n}/reviewers"),
        Some(&token),
        Some(&serde_json::json!({"reviewers": ["e2e-rhea", "e2e-sam"]})),
    );
    assert!(r.status < 300, "{}", r.body);
    // Rhea for 9 days (past the last age, 7), Sam for 3.
    server.db.execute(
        "UPDATE mr_reviewers r SET requested_at = now() - CASE s.name
             WHEN 'e2e-rhea' THEN interval '9 days' ELSE interval '3 days' END
         FROM users u JOIN namespaces s ON s.id = u.namespace_id
         WHERE u.id = r.user_id AND s.name IN ('e2e-rhea', 'e2e-sam')",
    );
}

/// A picture like that of a page: a bar at the top, and lines of text.
fn screenshot() -> Vec<u8> {
    let image = image::RgbImage::from_fn(640, 360, |x, y| {
        let line = (y.saturating_sub(80)) / 28;
        let is_text = y > 80 && (y - 80) % 28 < 10 && x > 40 && x < 600 - line * 53 % 300;
        image::Rgb(match (y < 48, is_text) {
            (true, _) => [36, 71, 58],
            (_, true) => [150, 160, 154],
            _ => [246, 247, 243],
        })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// alice/ci with two runs: one that failed, and one that never ends.
fn seed_ci(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "ci", "private");
    assert_eq!(made.status, 303);
    let token = slath_tests::http::create_token(&mut alice, "ci", &["repo:write"]);
    let runner = CiRunner::register(server, &token, "repos/alice/ci", "build-1");
    let about = json!({"version": "0.5.0", "jobs": 4, "containers": {
        "engine": "Podman", "version": "6.2.0", "is_rootless": true, "image": "debian:13",
        "memory_bytes": 4_294_967_296_u64, "cpu_millis": 2000, "processes": 4096,
        "disk_bytes": 21_474_836_480_u64, "may_change_users": false,
        "may_build_images": false,
    }});
    let checks = json!([
        {"code": "engine.works", "status": "ok"},
        {"code": "git.works", "status": "ok"},
        {"code": "disk.low", "status": "warn"},
    ]);
    runner.tell(&about, &checks);

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(w.join(".slath/workflows")).unwrap();
    let push = |text: &str| {
        std::fs::write(w.join("README.md"), text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", text]);
        let url = format!("http://git:{token}@{}/alice/ci.git", server.addr);
        git.ok(w, &["push", "-q", &url, "main"]);
    };
    std::fs::write(
        w.join(".slath/workflows/checks.yml"),
        "name: Checks\non: push\njobs:\n  build:\n    runs-on: linux\n    steps:\n      \
         - uses: actions/checkout@v6\n      - {name: Build, run: cargo build --locked}\n  \
         test:\n    needs: build\n    runs-on: linux\n    strategy:\n      fail-fast: false\n      matrix:\n        \
         toolchain: [stable, beta]\n    steps:\n      - {name: Run the tests, run: cargo test}\n      \
         - {name: Upload the report, run: ./report.sh}\n  publish:\n    needs: test\n    \
         runs-on: linux\n    steps: [{run: cargo publish}]\n",
    )
    .unwrap();
    std::fs::write(
        w.join(".slath/workflows/release.yml"),
        "name: Release\non:\n  workflow_dispatch:\n    inputs:\n      \
         version: {required: true, description: What to call it}\n      \
         channel: {type: choice, options: [stable, beta]}\n      \
         dry-run: {type: boolean, default: true, description: Build everything but publish nothing}\n      \
         retries: {type: number, default: 3}\njobs:\n  \
         release:\n    runs-on: linux\n    steps: [{run: ./release.sh}]\n",
    )
    .unwrap();
    let build = [
        (0, "Fetched 1 commit of alice/ci"),
        (1, "##[group]cargo build --locked"),
        (1, "   \u{1b}[1;32mCompiling\u{1b}[0m demo v0.1.0"),
        (1, "##[warning]unused variable: `count`"),
        (
            1,
            "    \u{1b}[1;32mFinished\u{1b}[0m `dev` profile in 41.20s",
        ),
        (1, "##[endgroup]"),
    ];
    let built = json!([
        step(0, 0, 4_000, "success"),
        step(1, 4_000, 44_000, "success")
    ]);
    let tests = [
        (0, "running 3 tests"),
        (0, "test parses_numbers ... \u{1b}[32mok\u{1b}[0m"),
        (0, "test parses_text ... \u{1b}[31mFAILED\u{1b}[0m"),
        (0, "##[error]The program ended with the code 101."),
    ];
    push("Parse text");
    let archive: &[u8] = &[0; 34_567];
    let kept = [("demo-linux-x86_64", None, archive)];
    runner.work("build", (&build, &kept), &built, Some(true));
    let failed = json!([step(0, 0, 70_000, "failure"), step(1, 70_000, 0, "skipped")]);
    let image = screenshot();
    let kept = [("screenshot", Some("parses-text.png"), &image[..])];
    runner.work("test (stable)", (&tests, &kept), &failed, Some(false));
    let passed = json!([
        step(0, 0, 50_000, "success"),
        step(1, 50_000, 6_000, "success")
    ]);
    runner.work("test (beta)", (&tests[..2], &[]), &passed, Some(true));
    server.db.execute(
        "INSERT INTO ci_caches (id, repo_id, trust, ref, key, version, sha256, size_bytes)
         SELECT gen_random_uuid(), repo_id, trust, ref, key, repeat('a', 64), repeat('b', 64), size
         FROM workflow_runs, (VALUES ('cargo-1', 2100000000), ('npm-1', 480000000)) c (key, size)",
    );
    server.db.execute(
        "INSERT INTO commit_statuses (id, repo_id, commit_oid, context, state, description,
             creator_kind, ci_event, origin)
         SELECT gen_random_uuid(), repo_id, commit_oid, 'ci/Docs/' || job, 'skipped',
             'Nothing that it''s for has changed', 'ci', 'push', 'bot'
         FROM workflow_runs, (VALUES ('links'), ('spelling')) v (job) WHERE number = 1",
    );
    // As if it had taken some time.
    server.db.execute(
        "UPDATE workflow_runs SET created_at = now() - interval '10 minutes',
             started_at = now() - interval '10 minutes',
             finished_at = now() - interval '465 seconds';
         UPDATE ci_jobs SET queued_at = now() - interval '10 minutes',
             started_at = now() - interval '597 seconds',
             finished_at = now() - interval '549 seconds' WHERE key = 'build';
         UPDATE ci_jobs SET queued_at = now() - interval '549 seconds',
             started_at = now() - interval '545 seconds' + position * interval '20 seconds',
             finished_at = now() - interval '475 seconds' + position * interval '6 seconds'
             WHERE key = 'test';",
    );
    // Three that went well before, so it's known how long the next one may
    // take: longer than all browser tests together, or nothing would be left
    // of it when they look.
    server.db.execute(
        "INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, actor_id, trust, contexts, state,
             created_at, started_at, finished_at)
         SELECT gen_random_uuid(), repo_id, n, trigger_key || n, workflow_path, workflow_name,
             workflow_blob_oid, commit_oid, ref, event, actor_id, trust, contexts, 'success',
             started_at - interval '2 hours', started_at - interval '2 hours',
             started_at - interval '48 minutes'
         FROM workflow_runs, generate_series(2, 4) n;
         INSERT INTO workflow_jobs (run_id, key, position, needs, outcome)
         SELECT r.id, key, position, needs, 'success'
         FROM workflow_jobs, workflow_runs r WHERE r.number > 1;
         INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels,
             payload, matrix, strategy, continue_on_error, timeout_minutes, state, queued_at,
             started_at, finished_at)
         SELECT gen_random_uuid(), r.id, v.key, r.repo_id, r.trust, j.position,
             CASE v.key WHEN 'publish' THEN 'publish' ELSE j.name END,
             CASE v.key WHEN 'publish' THEN 'ci/Checks/publish' ELSE j.context END,
             labels, payload, matrix, strategy, continue_on_error, timeout_minutes, 'success',
             r.started_at, r.started_at, r.started_at + took + r.number * interval '8 seconds'
         FROM ci_jobs j, workflow_runs r, (VALUES ('build', 'build', interval '48 seconds'),
             ('test', 'test', interval '70 minutes'), ('publish', 'build', interval '1 minute'))
             v (key, like_key, took)
         WHERE r.number > 1 AND j.key = v.like_key;
         UPDATE repositories SET next_run_number = 5 WHERE next_run_number = 2;",
    );
    push("Parse text with spaces");
    let kept = [("coverage", Some("coverage.txt"), &b"81 %\n"[..])];
    runner.work("build", (&build, &kept), &built, Some(true));
    let running = json!([{"step": 0, "state": {"running": {"started_ms": 0}}}]);
    runner.work("test (stable)", (&tests[..2], &[]), &running, None);
}

/// alice/again with a merge request whose test passed only on the second
/// attempt of run 1, and a cancelled run for each combination of browser,
/// theme, and viewport, which its tests may run again.
fn seed_ci_again(server: &TestServer, git: &GitClient) {
    const COMBINATIONS: u32 = 12;
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "again", "private");
    assert_eq!(made.status, 303);
    let token = slath_tests::http::create_token(&mut alice, "again", &["repo:write", "mrs:write"]);
    let runner = CiRunner::register(server, &token, "repos/alice/again", "build-1");
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(w.join(".slath/workflows")).unwrap();
    let url = format!("http://git:{token}@{}/alice/again.git", server.addr);
    let push = |file: &str, text: &str, about: &str, branch: &str| {
        std::fs::write(w.join(file), text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", about]);
        git.ok(w, &["push", "-q", &url, &format!("HEAD:{branch}")]);
    };
    let workflow = "name: Checks\non:\n  push: {branches: [slow]}\n  workflow_dispatch:\njobs:\n  \
        build:\n    runs-on: linux\n    steps: [{name: Build, run: cargo build}]\n  \
        test:\n    needs: build\n    runs-on: linux\n    steps: [{name: Test, run: cargo test}]\n";
    push(
        ".slath/workflows/checks.yml",
        workflow,
        "Check every change",
        "main",
    );
    push("wait.txt", "10 s\n", "Wait longer for the database", "slow");
    let call = |path: &str, body: Value| -> Value {
        let path = format!("/api/v1/repos/alice/again{path}");
        let r = server
            .client()
            .api("POST", &path, Some(&token), Some(&body));
        assert!(r.status < 300, "{path}: {}", r.body);
        r.json()
    };
    let steps = |outcome: &str| {
        json!([{"step": 0, "state": {"finished":
            {"started_ms": 0, "took_ms": 9_000, "outcome": outcome}}}])
    };
    let kept = [("demo", None, &b"PK"[..])];
    let built = [(0, "Finished `dev` profile in 8.70s")];
    runner.work("build", (&built, &kept), &steps("success"), Some(true));
    let late = [(0, "##[error]The database didn't answer in time.")];
    runner.work("test", (&late, &[]), &steps("failure"), Some(false));
    let state = "SELECT r.state FROM workflow_runs r JOIN repositories p ON p.id = r.repo_id
                 WHERE p.name = 'again' AND r.number = 1";
    let start = std::time::Instant::now();
    while server.db.query_one(state) != "failure" {
        assert!(start.elapsed().as_secs() < 30, "the run doesn't end");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    call(
        "/merge-requests",
        json!({
            "title": "Wait longer for the database", "source_branch": "slow", "target_branch": "main",
        }),
    );
    call("/runs/1/rerun", json!({"jobs": "failed"}));
    let passed = [(0, "test result: ok. 12 passed")];
    runner.work("test", (&passed, &[]), &steps("success"), Some(true));
    for number in 2..2 + COMBINATIONS {
        let run = call("/runs", json!({"workflow": "checks.yml", "ref": "main"}));
        assert_eq!(run["number"], number);
        call(&format!("/runs/{number}/cancel"), json!({}));
    }
}

/// alice/robots, where bots' code runs without an approval. A bot has pushed
/// a branch: one of its runs waits for a runner for one job, and one, which
/// reads a secret, for a person.
fn seed_ci_bots(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "robots", "private");
    assert_eq!(made.status, 303);
    let token = slath_tests::http::create_token(&mut alice, "robots", &["repo:write"]);
    let args = "admin create-bot --owner alice --name e2e-coder --token-scopes repo:write \
                --repo alice/robots --output json";
    let (ok, out, err) = server.slath(&args.split_whitespace().collect::<Vec<_>>(), None);
    assert!(ok, "{out}{err}");
    let bot: Value = serde_json::from_str(&out).unwrap();
    let call = |method: &str, path: &str, body: Value| {
        let path = format!("/api/v1/repos/alice/robots{path}");
        let r = server
            .client()
            .api(method, &path, Some(&token), Some(&body));
        assert!(r.status < 300, "{path}: {}", r.body);
    };
    let write = json!({"role": "write"});
    call("PUT", "/collaborators/e2e-coder", write);
    let isolated = json!({"trust_bot_runs": "isolated"});
    call("PATCH", "/ci/settings", isolated);
    // It isn't for one job, so none of the bot's go to it.
    CiRunner::register(server, &token, "repos/alice/robots", "build-1");

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    let push = |token: &str, about: &str, branch: &str| {
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", about]);
        let url = format!("http://git:{token}@{}/alice/robots.git", server.addr);
        git.ok(w, &["push", "-q", &url, &format!("HEAD:{branch}")]);
    };
    let workflows = w.join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    for (name, step) in [
        ("Checks", "{run: cargo test}"),
        (
            "Preview",
            "{run: ./preview.sh, env: {KEY: \"${{ secrets.PREVIEW_KEY }}\"}}",
        ),
    ] {
        let text = format!(
            "name: {name}\non: {{push: {{branches: [\"agent/**\"]}}}}\njobs:\n  \
             {}:\n    runs-on: linux\n    steps: [{step}]\n",
            name.to_lowercase()
        );
        std::fs::write(workflows.join(format!("{name}.yml")), text).unwrap();
    }
    push(&token, "Check what agents push", "main");
    std::fs::write(w.join("parse.txt"), "Read each line once.\n").unwrap();
    let bot_token = bot["token"].as_str().unwrap();
    push(bot_token, "Read each line once", "agent/faster");
    let states = "SELECT coalesce(string_agg(r.state, ' ' ORDER BY r.number), 'none yet')
                  FROM workflow_runs r JOIN repositories p ON p.id = r.repo_id
                  WHERE p.name = 'robots'";
    let start = std::time::Instant::now();
    // A run counts as running while its jobs wait for a runner.
    loop {
        let states = server.db.query_one(states);
        if states == "running awaiting_approval" {
            break;
        }
        let in_time = start.elapsed().as_secs() < 30;
        assert!(in_time, "the runs of the bot are {states:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// alice/images, where images are built on a machine that takes no code from
/// outside. A bot has opened two merge requests, whose runs are approved.
/// Someone has reviewed the second one.
fn seed_ci_trusted(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "images", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "mrs:write"];
    let token = slath_tests::http::create_token(&mut alice, "images", &scopes);
    let args = "admin create-bot --owner alice --name e2e-packer --repo alice/images \
                --token-scopes repo:write,mrs:write --output json";
    let (ok, out, err) = server.slath(&args.split_whitespace().collect::<Vec<_>>(), None);
    assert!(ok, "{out}{err}");
    let bot: Value = serde_json::from_str(&out).unwrap();
    let bot = bot["token"].as_str().unwrap();
    let call = |who: &str, method: &str, path: &str, body: Value| {
        let path = format!("/api/v1/repos/alice/images{path}");
        let r = server.client().api(method, &path, Some(who), Some(&body));
        assert!(r.status < 300, "{path}: {}", r.body);
    };
    let write = json!({"role": "write"});
    call(&token, "PUT", "/collaborators/e2e-packer", write);
    let secret = json!({"value": "not a real key"});
    call(&token, "PUT", "/ci/secrets/REGISTRY_KEY", secret);
    let runner = CiRunner::register(server, &token, "repos/alice/images", "tests-1");
    CiRunner::register(server, &token, "repos/alice/images", "images-1");
    server.db.execute(
        "UPDATE runners r SET accepts_external = r.name = 'tests-1',
             mode = CASE r.name WHEN 'images-1' THEN 'host' ELSE r.mode END,
             labels = CASE r.name WHEN 'images-1' THEN '{docker}' ELSE r.labels END
         FROM repositories p WHERE p.id = r.repo_id AND p.name = 'images'",
    );

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    let push = |token: &str, about: &str, branch: &str| {
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", about]);
        let url = format!("http://git:{token}@{}/alice/images.git", server.addr);
        git.ok(w, &["push", "-q", &url, &format!("HEAD:{branch}")]);
    };
    let workflows = w.join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let workflow = "name: Images\non: pull_request\njobs:\n  \
        test:\n    runs-on: linux\n    steps: [{run: make test}]\n  \
        image:\n    runs-on: docker\n    steps:\n      \
        - run: make image\n        env: {KEY: '${{ secrets.REGISTRY_KEY }}'}\n";
    std::fs::write(workflows.join("images.yml"), workflow).unwrap();
    push(&token, "Build images", "main");
    let waits = "SELECT count(*)::text FROM workflow_runs r JOIN repositories p ON p.id = r.repo_id
                 WHERE p.name = 'images' AND r.state = 'awaiting_approval'";
    for (number, about) in [(1, "Start faster"), (2, "Use a smaller image")] {
        std::fs::write(w.join("Dockerfile"), format!("# {about}\n")).unwrap();
        let branch = format!("agent/{number}");
        push(bot, about, &branch);
        let open = json!({"title": about, "source_branch": branch, "target_branch": "main"});
        call(bot, "POST", "/merge-requests", open);
        let start = std::time::Instant::now();
        while server.db.query_one(waits) != "1" {
            assert!(start.elapsed().as_secs() < 30, "no run waits for approval");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let approve = format!("/runs/{number}/approve");
        call(&token, "POST", &approve, json!({}));
        let steps = json!([{"step": 0, "state": {"finished":
            {"started_ms": 0, "took_ms": 9_000, "outcome": "success"}}}]);
        let passed = [(0, "test result: ok. 12 passed")];
        runner.work("test", (&passed, &[]), &steps, Some(true));
    }
    let review = json!({"verdict": "comment", "body": "The image is half as large now."});
    call(&token, "POST", "/merge-requests/2/reviews", review);
}

/// alice/pipeline with a merge request that changes its workflows in every
/// way: one has other jobs, one is new, one is gone, and one has an error.
fn seed_ci_changes(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "pipeline", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "mrs:write"];
    let token = slath_tests::http::create_token(&mut alice, "pipeline", &scopes);
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    let workflows = w.join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let write = |name: &str, text: &str| std::fs::write(workflows.join(name), text).unwrap();
    let push = |about: &str, branch: &str| {
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", about]);
        let url = format!("http://git:{token}@{}/alice/pipeline.git", server.addr);
        git.ok(w, &["push", "-q", &url, &format!("HEAD:{branch}")]);
    };
    let other = "on: {push: {branches: [never]}}\njobs:\n  \
        mirror: {runs-on: linux, steps: [{run: ./mirror.sh}]}\n";
    write("mirror.yml", &format!("name: Mirror\n{other}"));
    write("spelling.yml", other);
    write(
        "checks.yml",
        "name: Checks\non: {push: {branches: [never]}}\njobs:\n  \
         build:\n    runs-on: linux\n    steps: [{run: cargo build --locked}]\n  \
         lint:\n    runs-on: linux\n    steps: [{run: cargo clippy}]\n  \
         test:\n    needs: build\n    runs-on: linux\n    \
         strategy: {matrix: {toolchain: [stable, beta]}}\n    steps: [{run: cargo test}]\n  \
         docs:\n    needs: build\n    runs-on: linux\n    steps: [{run: cargo doc}]\n",
    );
    push("Check every change", "main");
    std::fs::remove_file(workflows.join("mirror.yml")).unwrap();
    write(
        "spelling.yml",
        "on: push\njobs:\n  words: {steps: [{run: ./spelling.sh}]}\n",
    );
    write(
        "nightly.yml",
        "name: Nightly\non: {schedule: [{cron: '0 4 * * *'}]}\njobs:\n  \
         fuzz: {runs-on: [linux, large], steps: [{run: cargo fuzz}]}\n",
    );
    write(
        "checks.yml",
        "name: Checks\non:\n  push: {branches: [never]}\n  workflow_dispatch:\njobs:\n  \
         build:\n    runs-on: linux\n    steps: [{run: cargo build --locked}]\n  \
         lint:\n    runs-on: linux\n    steps: [{run: cargo clippy --workspace}]\n  \
         test:\n    needs: build\n    runs-on: [linux, gpu]\n    \
         strategy: {matrix: {toolchain: [stable, beta, nightly]}}\n    \
         steps: [{run: cargo test}]\n  \
         package-for-every-platform:\n    needs: [test, lint]\n    runs-on: linux\n    \
         steps: [{run: ./package.sh}]\n  \
         deploy:\n    needs: package-for-every-platform\n    \
         if: github.ref_name == 'main'\n    runs-on: linux\n    \
         permissions: {contents: write}\n    \
         steps: [{run: ./deploy.sh, env: {KEY: '${{ secrets.DEPLOY_KEY }}', \
         HOST: '${{ vars.DEPLOY_HOST }}'}}]\n",
    );
    push("Deploy from CI", "deploy");
    let body = json!({
        "title": "Deploy from CI", "source_branch": "deploy", "target_branch": "main",
    });
    let path = "/api/v1/repos/alice/pipeline/merge-requests";
    let r = server.client().api("POST", path, Some(&token), Some(&body));
    assert_eq!(r.status, 201, "{}", r.body);
}

/// Runs in two repositories of `e2e-org` that go on forever: in `api`, a job
/// has passed, one has failed, and one runs; in `website`, all wait.
fn seed_ci_org(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "ci-org", &["repo:write"]);
    for (repo, about) in [
        ("api", "Answer in half the time"),
        ("website", "Welcome everyone"),
    ] {
        let body = json!({"namespace": "e2e-org", "name": repo, "visibility": "private"});
        let mut c = server.client();
        let made = c.api("POST", "/api/v1/repos", Some(&token), Some(&body));
        assert_eq!(made.status, 201, "{}", made.body);
        let work = tempfile::tempdir().unwrap();
        let w = work.path();
        git.ok(w, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(w.join(".slath/workflows")).unwrap();
        let job = "{runs-on: linux, steps: [{run: make}]}";
        std::fs::write(
            w.join(".slath/workflows/checks.yml"),
            format!(
                "name: Checks\non: push\njobs:\n  build: {job}\n  lint: {job}\n  test: {job}\n  \
                 publish: {{needs: test, runs-on: linux, steps: [{{run: make}}]}}\n"
            ),
        )
        .unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", about]);
        let url = format!("http://git:{token}@{}/e2e-org/{repo}.git", server.addr);
        git.ok(w, &["push", "-q", &url, "main"]);
    }
    let of = "(SELECT r.id FROM workflow_runs r JOIN repositories p ON p.id = r.repo_id
               JOIN namespaces n ON n.id = p.namespace_id WHERE n.name = 'e2e-org'";
    let start = std::time::Instant::now();
    let planned = format!("SELECT count(*)::text FROM ci_jobs WHERE run_id IN {of})");
    while server.db.query_one(&planned) != "6" {
        assert!(start.elapsed().as_secs() < 30, "the runs don't start");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    server.db.execute(&format!(
        "UPDATE ci_jobs SET started_at = now() - interval '200 seconds',
             finished_at = CASE key WHEN 'test' THEN NULL ELSE now() - interval '90 seconds' END,
             state = CASE key WHEN 'build' THEN 'success' WHEN 'lint' THEN 'failure'
                 ELSE 'running' END
             WHERE run_id IN {of} AND p.name = 'api');
         UPDATE workflow_runs SET created_at = now() - interval '205 seconds',
             started_at = now() - interval '200 seconds' WHERE id IN {of} AND p.name = 'api')",
    ));
}

/// `alice/queue` with merge queues: that of `main` as it is on a busy day,
/// and for each project an empty one for `land/<project>`, with two merge
/// requests that are ready to join it.
fn seed_queue(server: &TestServer, git: &GitClient) {
    server.create_user("e2e-checks", PASSWORD, false);
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "queue", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "mrs:write"];
    let token = slath_tests::http::create_token(&mut alice, "queue", &scopes);
    let mut checks = server.login("e2e-checks", PASSWORD);
    let checks = slath_tests::http::create_token(&mut checks, "queue", &["statuses:write"]);
    let call = |token: &str, method: &str, path: &str, body: Option<serde_json::Value>| {
        let path = format!("/api/v1/repos/alice/queue{path}");
        let r = server
            .client()
            .api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{method} {path}: {}", r.body);
        r.json()
    };
    let write = json!({"role": "write"});
    call(&token, "PUT", "/collaborators/e2e-checks", Some(write));

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = format!("http://git:{token}@{}/alice/queue.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    let commit = |file: &str, text: &str, title: &str| {
        std::fs::write(w.join(file), text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", title]);
    };
    commit("prices.txt", "1\n", "Start with the prices");
    let mut branches = vec!["main".to_owned()];
    let titles = [
        ("round", "prices.txt", "Round prices to cents"),
        ("stock", "stock.txt", "Show what is in stock"),
        (
            "currency",
            "prices.txt",
            "Show prices in the currency of the visitor",
        ),
        ("search", "search.txt", "Find articles by their number"),
        ("print", "print.txt", "Print the bill"),
        ("export", "export.txt", "Export the orders as a table"),
    ];
    let mut wanted = Vec::new();
    for (name, file, title) in titles {
        git.ok(w, &["switch", "-q", "-c", name, "main"]);
        commit(file, name, title);
        branches.push(name.to_owned());
        wanted.push((name.to_owned(), "main".to_owned(), title.to_owned()));
    }
    for p in PROJECTS {
        let target = format!("land/{p}");
        git.ok(w, &["branch", "-q", &target, "main"]);
        branches.push(target.clone());
        for part in ["first", "second"] {
            let name = format!("{part}/{p}");
            git.ok(w, &["switch", "-q", "-c", &name, "main"]);
            commit(&format!("{part}.txt"), part, &format!("Add the {part}"));
            branches.push(name.clone());
            wanted.push((name, target.clone(), format!("Add the {part} for {p}")));
        }
    }
    let mut push = vec!["push", "-q", &url];
    push.extend(branches.iter().map(String::as_str));
    git.ok(w, &push);
    for pattern in ["main", "land/*"] {
        let rule = json!({"pattern": pattern, "required_status_contexts": ["ci/test"],
            "required_approvals": 0, "merge_queue_minutes": 1440});
        call(&token, "POST", "/protections", Some(rule));
    }
    let report = |commit: &serde_json::Value, context: &str, state: &str| {
        let path = format!("/statuses/{}", commit.as_str().unwrap());
        let status = json!({"context": context, "state": state});
        call(&checks, "POST", &path, Some(status));
    };
    for (n, (source, target, title)) in (1..).zip(&wanted) {
        let body = json!({"source_branch": source, "target_branch": target, "title": title});
        call(&token, "POST", "/merge-requests", Some(body));
        let mut mr = json!({"revisions": 0});
        while mr["revisions"] == 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            mr = call(&token, "GET", &format!("/merge-requests/{n}"), None);
        }
        report(&mr["head_oid"], "ci/test", "success");
        // The last one of `main` is ready, but nobody has added it.
        if n < titles.len() {
            let body = json!({"strategy": "merge-commit", "expected_head_oid": mr["head_oid"]});
            let path = format!("/merge-requests/{n}/queue");
            call(&token, "POST", &path, Some(body));
        }
    }
    let queue = || call(&token, "GET", "/merge-queue", None)["entries"].clone();
    let state = |entry: &serde_json::Value| entry["queue"]["state"].as_str().unwrap().to_owned();
    let expected = ["testing", "testing", "blocked", "testing", "waiting"];
    let mut entries = queue();
    for _ in 0..200 {
        if entries.as_array().unwrap().iter().map(state).eq(expected) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        entries = queue();
    }
    assert!(
        entries.as_array().unwrap().iter().map(state).eq(expected),
        "{entries}"
    );
    let of = |at: usize, context: &str, state: &str| {
        report(&entries[at]["queue"]["candidate_oid"], context, state);
    };
    of(0, "ci/build", "success");
    of(0, "ci/lint", "success");
    of(0, "ci/test", "pending");
    of(1, "ci/build", "success");
    of(1, "ci/test", "pending");
    of(3, "ci/build", "success");
    of(3, "ci/test", "failure");
}

/// `alice/lanes`, whose merge queue has lanes: two merge requests wait in
/// the project `web`, two in `api` and `docs`.
fn seed_lanes(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "lanes", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "mrs:write"];
    let token = slath_tests::http::create_token(&mut alice, "lanes", &scopes);
    let mut checks = server.login("e2e-checks", PASSWORD);
    let checks = slath_tests::http::create_token(&mut checks, "lanes", &["statuses:write"]);
    let call = |token: &str, method: &str, path: &str, body: Option<serde_json::Value>| {
        let path = format!("/api/v1/repos/alice/lanes{path}");
        let r = server
            .client()
            .api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{method} {path}: {}", r.body);
        r.json()
    };
    let write = json!({"role": "write"});
    call(&token, "PUT", "/collaborators/e2e-checks", Some(write));
    // It has no issues, but takes private reports.
    let off = json!({"issues_enabled": false});
    call(&token, "PATCH", "", Some(off));
    server
        .db
        .execute("UPDATE repositories SET private_reports = true WHERE name = 'lanes'");

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = format!("http://git:{token}@{}/alice/lanes.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    let commit = |files: &[(&str, &str)], title: &str| {
        for (file, text) in files {
            let file = w.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", title]);
    };
    let projects = "[web]\nroot = \"web\"\n[api]\nroot = \"api\"\n[docs]\nroot = \"docs\"\n";
    let first = [
        (".slath/projects.toml", projects),
        ("web/a", "a"),
        ("api/a", "a"),
        ("docs/a", "a"),
    ];
    commit(&first, "Start with three projects");
    let wanted: [(&str, &[&str], &str); 4] = [
        ("cents", &["web/cents"], "Round prices to cents"),
        ("ids", &["api/ids"], "Answer with a request ID"),
        ("euros", &["web/euros"], "Show prices in euros"),
        (
            "pages",
            &["api/pages", "docs/pages"],
            "Page through long lists",
        ),
    ];
    let mut push = vec!["push", "-q", &url, "main"];
    for (branch, files, title) in wanted {
        git.ok(w, &["switch", "-q", "-c", branch, "main"]);
        let files: Vec<(&str, &str)> = files.iter().map(|file| (*file, branch)).collect();
        commit(&files, title);
        push.push(branch);
    }
    git.ok(w, &push);
    let rule = json!({"pattern": "main", "required_status_contexts": ["ci/test"],
        "required_approvals": 0, "merge_queue_minutes": 1440, "merge_queue_lanes": true,
        "merge_queue_batch": 4});
    call(&token, "POST", "/protections", Some(rule));
    let report = |commit: &serde_json::Value, state: &str| {
        let path = format!("/statuses/{}", commit.as_str().unwrap());
        let status = json!({"context": "ci/test", "state": state});
        call(&checks, "POST", &path, Some(status));
    };
    for (n, (source, _, title)) in (1..).zip(wanted) {
        let body = json!({"source_branch": source, "target_branch": "main", "title": title});
        call(&token, "POST", "/merge-requests", Some(body));
        let mut mr = json!({"revisions": 0});
        while mr["revisions"] == 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            mr = call(&token, "GET", &format!("/merge-requests/{n}"), None);
        }
        report(&mr["head_oid"], "success");
        // What a build tool may say about two of them.
        let targets = match n {
            1 => json!([
                "//web:app",
                "//web:cart",
                "//web:prices",
                "//web:test",
                "//e2e:shop"
            ]),
            2 => json!(["//api:server", "//api:test"]),
            _ => json!([]),
        };
        let path = format!("/statuses/{}", mr["head_oid"].as_str().unwrap());
        let status = json!({"context": "build/affected", "state": "success",
            "affected_targets": targets});
        call(&checks, "POST", &path, Some(status));
        let body = json!({"strategy": "merge-commit", "expected_head_oid": mr["head_oid"]});
        let path = format!("/merge-requests/{n}/queue");
        call(&token, "POST", &path, Some(body));
    }
    let queue = || call(&token, "GET", "/merge-queue", None)["entries"].clone();
    let mut entries = queue();
    for _ in 0..200 {
        let is_tested = |e: &serde_json::Value| e["queue"]["state"] == "testing";
        if entries.as_array().unwrap().iter().all(is_tested) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        entries = queue();
    }
    for at in [0, 1, 3] {
        report(&entries[at]["queue"]["candidate_oid"], "pending");
    }
}

/// `alice/handbook`, where changes of the documentation land without a
/// review: a merge request of `e2e-author` that has landed so for each
/// project.
fn seed_landings(server: &TestServer, git: &GitClient) {
    server.create_user("e2e-author", PASSWORD, false);
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "handbook", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "mrs:write"];
    let alice = slath_tests::http::create_token(&mut alice, "handbook", &scopes);
    let mut author = server.login("e2e-author", PASSWORD);
    let author = slath_tests::http::create_token(&mut author, "handbook", &scopes);
    let call = |token: &str, method: &str, path: &str, body: Option<serde_json::Value>| {
        let path = format!("/api/v1/repos/alice/handbook{path}");
        let r = server
            .client()
            .api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{method} {path}: {}", r.body);
        r.json()
    };
    let write = json!({"role": "write"});
    call(&alice, "PUT", "/collaborators/e2e-author", Some(write));

    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    let url = format!("http://git:{alice}@{}/alice/handbook.git", server.addr);
    git.ok(w, &["init", "-q", "-b", "main"]);
    let commit = |file: &str, text: &str, title: &str| {
        let file = w.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        git.ok(w, &["add", "-A"]);
        git.ok(w, &["commit", "-q", "-m", title]);
    };
    let classes = "[docs]\npaths = [\"docs/**\"]\n";
    commit(".slath/paths.toml", classes, "Say what documentation is");
    let mut push = vec!["push", "-q", &url, "main"];
    // Two more show in the branch's rules how the tiers turned out.
    let branches = || PROJECTS.into_iter().chain(["office", "interns"]);
    for p in branches() {
        git.ok(w, &["switch", "-q", "-c", p, "main"]);
        let text = format!("Holidays with {p}\n");
        commit(&format!("docs/{p}.md"), &text, "Explain the holidays");
        push.push(p);
    }
    git.ok(w, &push);
    let rule = json!({"pattern": "main", "required_approvals": 1, "tiers": [
        {"name": "standard"}, {"name": "docs", "only": ["docs"], "approvals": 0}]});
    call(&alice, "POST", "/protections", Some(rule));
    for (n, p) in (1..).zip(branches()) {
        let title = format!("Explain the holidays for {p}");
        let body = json!({"source_branch": p, "title": title});
        call(&author, "POST", "/merge-requests", Some(body));
        let mut mr = json!({"revisions": 0});
        while mr["revisions"] == 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            mr = call(&author, "GET", &format!("/merge-requests/{n}"), None);
        }
        let body = json!({"strategy": "merge-commit", "expected_head_oid": mr["head_oid"]});
        let path = format!("/merge-requests/{n}/merge");
        call(&author, "POST", &path, Some(body));
    }

    // One of them landed some weeks ago, and the other is undone.
    server.db.execute(
        "UPDATE mr_landings l SET landed_at = l.landed_at - interval '20 days'
         FROM merge_requests m WHERE m.id = l.mr_id AND m.title LIKE '%for office'",
    );
    git.ok(w, &["fetch", "-q", &url, "main"]);
    git.ok(w, &["switch", "-q", "--detach", "FETCH_HEAD"]);
    git.ok(w, &["rm", "-q", "docs/interns.md"]);
    git.ok(w, &["commit", "-q", "-m", "Interns have the same holidays"]);
    git.ok(w, &["push", "-q", &url, "HEAD:main"]);
    while call(&alice, "GET", "/landings/outcomes", None)["tiers"][0]["reverted"] == 0 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Two accounts without a password, as sign-in providers make them:
/// `e2e-linked` with a passkey and a link to a provider, `e2e-provider`
/// with only the link. The provider isn't configured. Their sessions have
/// the IDs in tests/e2e/fixtures.ts.
fn seed_without_password(server: &TestServer) {
    for (name, session) in [
        ("e2e-linked", "e2e-session-of-the-account-with-a-passkey-1"),
        (
            "e2e-provider",
            "e2e-session-of-the-account-with-a-link-only",
        ),
    ] {
        server.create_user(name, PASSWORD, false);
        let user = format!(
            "(SELECT u.id FROM users u JOIN namespaces n ON n.id = u.namespace_id WHERE n.name = '{name}')"
        );
        server.db.execute(&format!(
            "INSERT INTO oidc_identities (issuer, subject, user_id, provider_key, email)
             VALUES ('https://id.example.org', '{name}', {user}, 'company', '{name}@example.org')"
        ));
        server.db.execute(&format!(
            "INSERT INTO sessions (id_hash, user_id, expires_at, auth_level, sudo_until)
             VALUES (sha256('{session}'), {user}, now() + interval '1 day', 'passkey',
                     now() + interval '1 day')"
        ));
    }
    server.db.execute(
        "INSERT INTO webauthn_credentials (id, user_id, credential_id, passkey, name)
         SELECT gen_random_uuid(), u.id, '\\x01',
                '{\"cred\": {\"extensions\": {\"cred_props\": {\"Unsigned\": {\"rk\": true}}}}}', 'Laptop'
           FROM users u JOIN namespaces n ON n.id = u.namespace_id WHERE n.name = 'e2e-linked'",
    );
    server.db.execute(
        "UPDATE users u SET password_hash = NULL FROM namespaces n
          WHERE n.id = u.namespace_id AND n.name IN ('e2e-linked', 'e2e-provider')",
    );
}

/// alice/tool with releases in every state, and two tags without one for
/// each browser that runs the tests.
fn seed_releases(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "tool", "private");
    assert_eq!(made.status, 303);
    let token = slath_tests::http::create_token(&mut alice, "tool", &["repo:write"]);
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README.md"), "# Tool\n\nSorts photos by place.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Sort photos by place"]);
    let versions = ["v1.0.0", "v1.1.0", "v1.2.0", "v2.0.0-rc.1", "v2.0.0"];
    let tries = (0..12).flat_map(|n| [format!("try-{n}"), format!("wrong-{n}")]);
    for tag in versions.map(str::to_owned).into_iter().chain(tries) {
        git.ok(w, &["tag", "-am", &format!("Tool {tag}"), &tag]);
    }
    let url = format!("http://git:{token}@{}/alice/tool.git", server.addr);
    git.ok(w, &["push", "-q", "--tags", &url, "main"]);

    let call = |method: &str, path: &str, body: Value| -> Value {
        let path = format!("/api/v1/repos/alice/tool/releases{path}");
        let r = server
            .client()
            .api(method, &path, Some(&token), Some(&body));
        assert!(r.status < 300, "{path}: {}", r.body);
        r.json()
    };
    for (n, tag) in versions.into_iter().enumerate() {
        let notes = "Photos are sorted **by place** now.\n\n- Folders are named after towns.\n\
                     - A photo without a place stays where it is.\n\n\
                     Before you upgrade, run `tool backup`.\n";
        let made = call(
            "POST",
            "",
            json!({"tag": tag, "title": format!("Tool {}", &tag[1..]), "notes": notes,
                "prerelease": tag.contains("rc")}),
        );
        let id = made["id"].as_str().unwrap();
        let mut files = Vec::new();
        for system in [
            "linux-x86_64.tar.gz",
            "macos-arm64.tar.gz",
            "windows-x86_64.zip",
        ] {
            let name = format!("tool-{}-{system}", &tag[1..]);
            let path = format!("/api/v1/repos/alice/tool/releases/{id}/assets/{name}");
            let auth = format!("Bearer {token}");
            let content = format!("{name}\n").repeat(40_000 + 9_000 * n);
            let body = ("application/octet-stream", content.into_bytes());
            let r = server
                .client()
                .request("PUT", &path, &[("authorization", &auth)], Some(body));
            assert_eq!(r.status, 201, "{}", r.body);
            files.push(json!({"name": name, "sha256": r.json()["sha256"]}));
        }
        // The last one stays a draft.
        if tag != "v2.0.0" {
            let seen = json!({ "expected_assets": files });
            call("POST", &format!("/{id}/publish"), seen);
        }
        if tag == "v1.1.0" {
            let why = json!({"reason": "It moved photos without a place to the trash. Use 1.2.0."});
            call("POST", &format!("/{id}/withdraw"), why);
        }
    }
    server.db.execute(
        "UPDATE releases SET published_at = now() - CASE tag WHEN 'v1.0.0' THEN interval '70 days'
             WHEN 'v1.1.0' THEN interval '31 days' WHEN 'v1.2.0' THEN interval '30 days'
             ELSE interval '2 days' END
         WHERE published_at IS NOT NULL",
    );
}

/// A repository whose issues and merge requests start from templates, one
/// of which is broken.
fn seed_templates(server: &TestServer, git: &GitClient) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "helpdesk", "private");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "issues:write"];
    let token = slath_tests::http::create_token(&mut alice, "helpdesk", &scopes);
    let label = json!({"name": "needs triage", "color": "9a6700"});
    let path = "/api/v1/repos/alice/helpdesk/labels";
    let r = server
        .client()
        .api("POST", path, Some(&token), Some(&label));
    assert_eq!(r.status, 201, "{}", r.body);
    let files = [
        (
            "issue_templates/1-bug.md",
            "---\nname: Something doesn't work\nabout: Tell us what happened, and we look into it.\n\
             title: \"[Bug]\"\nlabels: bug, needs triage\nassignees: alice\n---\n\
             **What happened?**\n\n\n**What did you expect?**\n\n",
        ),
        (
            "issue_templates/2-idea.md",
            "---\nname: Idea\nabout: What would make your work easier?\n---\nI would like to…\n",
        ),
        (
            "issue_templates/3-question.md",
            "---\nabout: Anything else\n---\nI wonder…\n",
        ),
        (
            "issue_templates/config.yml",
            "contact_links:\n  - name: Report a security problem\n    url: SECURITY.md\n    \
             about: Not in public, please.\n  - name: Chat with others\n    \
             url: https://chat.example.org/room\n",
        ),
        (
            "merge_request_template.md",
            "**Why?**\n\n\n**How can it be tried?**\n",
        ),
    ];
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(w.join(".slath/issue_templates")).unwrap();
    for (name, text) in files {
        std::fs::write(w.join(".slath").join(name), text).unwrap();
    }
    std::fs::write(w.join("SECURITY.md"), "Write to security@example.org.\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Begin with templates"]);
    git.ok(w, &["switch", "-q", "-c", "topic"]);
    std::fs::write(w.join("hours.txt"), "9 to 17\n").unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Say when we are there"]);
    let url = format!("http://git:{token}@{}/alice/helpdesk.git", server.addr);
    git.ok(w, &["push", "-q", &url, "main", "topic"]);
}

/// alice/safe, where `e2e-finder` has reported three security problems in
/// private: one is open, with a comment and a file, and two are closed.
fn seed_reports(server: &TestServer) {
    let mut alice = server.login("alice", PASSWORD);
    let made = slath_tests::http::create_repo(&mut alice, "alice", "safe", "public");
    assert_eq!(made.status, 303);
    let scopes = ["repo:write", "issues:write", "reports:write"];
    let owner = slath_tests::http::create_token(&mut alice, "safe", &scopes);
    for name in ["e2e-finder", "e2e-helper"] {
        server.create_user(name, PASSWORD, false);
    }
    let mut finder = server.login("e2e-finder", PASSWORD);
    let finder = slath_tests::http::create_token(&mut finder, "safe", &["reports:write"]);
    let call = |token: &str, method: &str, path: &str, body: Value| -> Value {
        let path = format!("/api/v1/repos/alice/safe{path}");
        let body = (!body.is_null()).then_some(body);
        let r = server
            .client()
            .api(method, &path, Some(token), body.as_ref());
        assert!(r.status < 300, "{path}: {}", r.body);
        serde_json::from_str(&r.body).unwrap_or(Value::Null)
    };
    call(&owner, "PATCH", "", json!({"private_reports": true}));
    call(
        &owner,
        "POST",
        "/issues",
        json!({"title": "Doors have no colors"}),
    );
    let file = |title: &str, body: &str| -> String {
        let made = call(
            &finder,
            "POST",
            "/reports",
            json!({"title": title, "body": body}),
        );
        format!("/reports/{}", made["id"].as_str().unwrap())
    };
    for (title, reason) in [
        ("The bell can be rung by anyone", "not_a_problem"),
        ("Old keys still open the garage", "fixed"),
    ] {
        let path = file(title, "I tried it at night.");
        call(
            &owner,
            "PATCH",
            &path,
            json!({"state": "closed", "reason": reason}),
        );
    }
    let open = file(
        "The code of the safe is in every log",
        "The door writes what somebody types into `door.log`:\n\n```text\n\
         12:00:01 typed 4711, open\n```\n\nWhoever reads logs can open the safe.",
    );
    let (kind, body) =
        slath_tests::http::multipart(&[("file", Some("door.log"), b"12:00:01 typed 4711, open\n")]);
    let auth = format!("Bearer {finder}");
    let path = format!("/api/v1/repos/alice/safe{open}/files");
    let headers = [("authorization", auth.as_str())];
    let r = server
        .client()
        .request("POST", &path, &headers, Some((&kind, body)));
    assert_eq!(r.status, 201, "{}", r.body);
    let log = r.json()["markdown"].as_str().unwrap().to_owned();
    call(
        &owner,
        "PUT",
        &format!("{open}/people/e2e-helper"),
        Value::Null,
    );
    let comments = format!("{open}/comments");
    let said = json!({"body": format!("Here is the whole log: {log}")});
    call(&finder, "POST", &comments, said);
    let said = json!({"body": "Thank you! We can see it, and work on it."});
    call(&owner, "POST", &comments, said);
}

/// Two accounts that alice has blocked, one of them with a note.
fn seed_blocks(server: &TestServer) {
    let mut alice = server.login("alice", PASSWORD);
    let page = "/-/settings/blocked";
    let notes = ["", "Copies the same advertisement into every issue"];
    for (name, note) in ["e2e-loud", "e2e-spam"].into_iter().zip(notes) {
        server.create_user(name, PASSWORD, false);
        if name == "e2e-spam" {
            // Why it's blocked, and what gets reported.
            let mut spam = server.login(name, PASSWORD);
            let scopes = ["repo:read", "issues:write"];
            let token = slath_tests::http::create_token(&mut spam, "spam", &scopes);
            let body = "Look here: https://watches.example\n".repeat(12);
            let issue = json!({"title": "Cheap watches!", "body": body});
            let path = "/api/v1/repos/alice/safe/issues";
            let mut api = server.client();
            let r = api.api("POST", path, Some(&token), Some(&issue));
            assert_eq!(r.status, 201, "{}", r.body);
        }
        let fields = [("username", name), ("note", note)];
        let r = slath_tests::http::submit(&mut alice, page, page, &fields);
        assert_eq!(r.status, 303, "{}", r.body);
    }
}

/// An account and an issue that two people have reported, and a report that's
/// resolved.
fn seed_content_reports(server: &TestServer) {
    let id = |query: &str| {
        server
            .db
            .query_one(&format!("SELECT id::text FROM {query}"))
    };
    let advertiser = id("users WHERE email = 'e2e-spam@example.org'");
    let other = id("users WHERE email = 'e2e-loud@example.org'");
    let issue = id("issues WHERE title = 'Cheap watches!'");
    let (issue, advertiser, other) = (
        format!("/-/report/issue/{issue}"),
        format!("/-/report/account/{advertiser}"),
        format!("/-/report/account/{other}"),
    );
    for (name, page, reason, note) in [
        ("e2e-helper", &other, "abuse", "Shouts at everybody"),
        (
            "e2e-finder",
            &issue,
            "spam",
            "The same is in three other projects.",
        ),
        ("e2e-helper", &issue, "spam", ""),
        (
            "e2e-helper",
            &advertiser,
            "other",
            "Makes a new account every week",
        ),
    ] {
        let mut client = server.login(name, PASSWORD);
        let fields = [("reason", reason), ("note", note)];
        let r = slath_tests::http::submit(&mut client, page, page, &fields);
        assert_eq!(r.status, 303, "{}", r.body);
    }
    server.db.execute(
        "UPDATE content_reports SET resolved_at = now(),
                resolved_by = (SELECT id FROM users WHERE email = 'sysadmin@example.org')
         WHERE reason = 'abuse'",
    );
}

fn timed<T>(step: &str, f: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let r = f();
    eprintln!(
        "e2e seed: {step} took {:.1} s",
        start.elapsed().as_secs_f64()
    );
    r
}

fn main() {
    // alice/demo (private) with content; accounts as in tests/e2e/fixtures.ts.
    // A host name, not an IP address: passkeys (WebAuthn) need one.
    // Webhooks may reach a local receiver (nothing listens there).
    // A run stays as it was seeded, though no runner reports.
    let inst = Instance::new(
        "[webhooks]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n\
         [ci]\nenabled = true\ntask_idle_timeout = \"1d\"\n[limits]\nci_task_wait = \"1s\"\nmerge_queue_candidates = 3\n\
         [ui]\nfooter_links = [\n  { title = \"Imprint\", url = \"https://example.org/imprint\" },\n  \
         { title = \"Privacy policy\", url = \"https://example.org/privacy\" },\n]\n",
    );
    let origin = inst.use_localhost();
    let started = std::time::Instant::now();
    // Strangers can make accounts, so what helps against spam shows.
    let open = [("SLATH__AUTH__REGISTRATION", "open")];
    let mut server = timed("start the server", || inst.start(&open));
    server.seed_repos(&[DEMO]);
    server.create_user("sysadmin", "e2e admin password", true);
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let w = work.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(w.join("src")).unwrap();
    std::fs::write(
        w.join("README.md"),
        "# Demo\n\nA repository for browser tests.\n\n<div hx-get=\"/-/logout\" hx-trigger=\"load\">injected</div>\n\n- [x] item\n\n```rust\nfn main() {}\n```\n",
    )
    .unwrap();
    std::fs::write(
        w.join("src/main.rs"),
        "fn main() {\n    println!(\"hello\");\n}\n",
    )
    .unwrap();
    // Descriptions for the built-in dependencies class and a class of
    // shell scripts, which the facts fixture's Cargo.lock and run.sh are
    // in: two described classes in a row.
    std::fs::create_dir_all(w.join(".slath")).unwrap();
    std::fs::write(
        w.join(".slath/paths.toml"),
        "[dependencies]\npaths = []\ndescription = \"Pin new dependencies to an exact version.\"\n\n\
         [scripts]\npaths = [\"**/*.sh\"]\n\
         description = \"Scripts run on every developer's machine: keep them to POSIX sh.\"\n",
    )
    .unwrap();
    git.ok(w, &["add", "-A"]);
    git.ok(w, &["commit", "-q", "-m", "Initial commit"]);
    std::fs::write(
        w.join("src/main.rs"),
        "fn main() {\n    println!(\"hello, world\");\n}\n",
    )
    .unwrap();
    git.ok(w, &["commit", "-qam", "Greet the world"]);
    let url = server.url(&DEMO);
    git.ok(w, &["push", "-q", &url, "main"]);
    // The stacks first: the "Recently pushed" banner shows the last push.
    let org_bot = timed("org bot", || seed_org_bot(&server));
    timed("stacks", || seed_stacks(&git, w, &url));
    timed("brief branches", || seed_brief_branches(&git, w, &url));
    timed("performance", || seed_performance(&server, &git, w, &url));
    timed("merge requests", || {
        seed_merge_requests(&server, &git, w, &url)
    });
    timed("diffs", || seed_diffs(&git, w, &url));
    timed("expand", || seed_expand(&git, w, &url));
    // After the others, so their merge request numbers stay; the jj-made
    // one before the Git pushes of outcomes, as the viewer's tool follows
    // their latest push.
    timed("jj conflict", || seed_jj_conflict(&server, &git, &url));
    timed("outcomes", || seed_outcomes(&server, &git, w, &url));
    timed("description", || seed_description(&server, &git, w, &url));
    timed("moved lines", || seed_moved_lines(&server, &git, w, &url));
    timed("change source", || {
        seed_change_source(&server, &git, w, &url)
    });
    // Needs e2e-agent from the merge requests.
    timed("outside contribution", || {
        seed_outside_contribution(&server, &git)
    });
    timed("ended consent", || seed_ended_consent(&server, &git));
    timed("triage", || seed_triage(&server, &git));
    timed("facts", || seed_facts(&server, &git, w, &url));
    timed("projects", || seed_projects(&server, &git));
    timed("org bot fixture", || {
        seed_org_bot_mr(&server, &git, w, &org_bot)
    });
    timed("waiting", || seed_waiting(&server, &git, w, &url));
    timed("without password", || seed_without_password(&server));
    timed("CI", || seed_ci(&server, &git));
    timed("CI again", || seed_ci_again(&server, &git));
    timed("changes of CI", || seed_ci_changes(&server, &git));
    timed("CI of bots", || seed_ci_bots(&server, &git));
    timed("CI on machines for trusted code", || {
        seed_ci_trusted(&server, &git);
    });
    timed("CI of an organization", || seed_ci_org(&server, &git));
    timed("merge queues", || seed_queue(&server, &git));
    timed("merge queue lanes", || seed_lanes(&server, &git));
    timed("landings", || seed_landings(&server, &git));
    timed("releases", || seed_releases(&server, &git));
    timed("templates", || seed_templates(&server, &git));
    timed("private reports", || seed_reports(&server));
    timed("blocks", || seed_blocks(&server));
    timed("reported content", || seed_content_reports(&server));
    // The browser tests sign in as alice with this password.
    assert_eq!(PASSWORD, "slath test password");
    eprintln!(
        "e2e seed: ready after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    println!("SLATH_E2E_URL={origin}");
    std::io::stdout().flush().unwrap();
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
    drop(server);
}
