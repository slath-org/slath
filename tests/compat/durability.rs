// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Power loss: every object file that a push or an operation on
//! the server writes is synced to disk before the ref that needs it moves,
//! and so is the ref. The server runs Git through a wrapper that turns on
//! Git's own trace, which counts the files each process syncs; the tests
//! compare that with the files that appeared or changed in the repository.
//! They don't see what Slath syncs itself: directories, `HEAD`, and config.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::http::create_token;
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer, git_bin};

use crate::fork_merge_requests::{api, commit, eventually, fork, token};
use crate::suggestions::{apply, mr, suggest, write};

/// One Git process, from its trace.
#[derive(Debug)]
struct Process {
    command: String,
    start: String,
    end: String,
    synced: u64,
}

struct World {
    s: TestServer,
    git: GitClient,
    alice: String,
    /// A clone of alice/demo, whose main has one commit.
    w: PathBuf,
    trace: PathBuf,
    /// What each `receive-pack` syncs without being asked to.
    unasked: u64,
    _dir: tempfile::TempDir,
}

/// The events of a trace. A process that still runs may be in the middle of
/// a line.
fn events(trace: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(trace).unwrap();
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// How many files were synced.
fn synced(events: &[Value]) -> u64 {
    events
        .iter()
        .filter(|e| {
            e["event"] == "counter" && e["category"] == "fsync" && e["name"] == "hardware-flush"
        })
        .filter_map(|e| e["count"].as_u64())
        .sum()
}

/// How many files a push of `w` syncs with syncing turned off: one up to
/// Git 2.56, none since 2.98.
fn synced_unasked(git: &GitClient, w: &Path, dir: &Path) -> u64 {
    let bare = dir.join("bare");
    git.ok(dir, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    let trace = dir.join("unasked");
    let program = format!(
        "GIT_TRACE2_EVENT='{}' '{}' -c core.fsync=none receive-pack",
        trace.display(),
        git_bin().display()
    );
    let program = format!("--receive-pack={program}");
    git.ok(w, &["push", "-q", &program, bare.to_str().unwrap(), "main"]);
    let events = events(&trace);
    assert!(events.iter().any(|e| e["name"] == "receive-pack"));
    synced(&events)
}

/// The object files of every repository below `dir`, loose ones and those
/// of packs.
fn object_files(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                left.push(path);
            } else if path.components().any(|c| c.as_os_str() == "objects")
                && !path.components().any(|c| c.as_os_str() == "info")
            {
                found.insert(path);
            }
        }
    }
    found
}

/// The content of every file with refs in a repository below `dir`. Not
/// the logs of refs: Git skips what it can't read there, and no ref needs
/// them.
fn ref_files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                if e.file_name() != "logs" {
                    left.push(path);
                }
            } else if path.file_name().is_some_and(|n| n == "packed-refs")
                || path.components().any(|c| c.as_os_str() == "refs")
            {
                let content = std::fs::read(&path).unwrap();
                found.insert(path, content);
            }
        }
    }
    found
}

impl World {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let trace = dir.path().join("trace");
        std::fs::create_dir(&trace).unwrap();
        let wrapper = dir.path().join("git");
        let script = format!(
            "#!/bin/sh\nGIT_TRACE2_EVENT='{}' exec '{}' \"$@\"\n",
            trace.display(),
            git_bin().display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = [("SLATH__GIT__BINARY", wrapper.to_str().unwrap())];
        let import = "[import]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";
        let s = TestServer::start_opts(&[DEMO], import, &env);
        // A repository's own config can't turn it off.
        let git = GitClient::new();
        let bare = s.repo_path(&DEMO);
        git.ok(&bare, &["config", "core.fsync", "none"]);
        git.ok(&bare, &["config", "core.fsyncMethod", "writeout-only"]);
        let alice = token(&s, "alice");
        let w = dir.path().join("w");
        std::fs::create_dir(&w).unwrap();
        git.ok(&w, &["init", "-q", "-b", "main"]);
        write(&git, &w, "notes.txt", "one\ntwo\nthree\n", "Add notes");
        git.ok(&w, &["remote", "add", "origin", &s.url(&DEMO)]);
        git.ok(&w, &["push", "-q", "origin", "main"]);
        let unasked = synced_unasked(&git, &w, dir.path());
        Self {
            s,
            git,
            alice,
            w,
            trace,
            unasked,
            _dir: dir,
        }
    }

    fn processes(&self) -> Vec<Process> {
        let mut all = Vec::new();
        for f in std::fs::read_dir(&self.trace).unwrap().flatten() {
            let events = events(&f.path());
            let time = |e: Option<&Value>| {
                e.and_then(|e| e["time"].as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            all.push(Process {
                command: events
                    .iter()
                    .find(|e| e["event"] == "cmd_name")
                    .and_then(|e| e["name"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                start: time(events.first()),
                end: time(events.last()),
                synced: synced(&events),
            });
        }
        all
    }

    /// Runs `f`, which writes objects, and checks that Git synced each file
    /// that appeared, and that no ref moved while it did. `kept` says
    /// whether they arrive as a pack.
    fn synced(&self, what: &str, kept: bool, f: impl FnOnce()) {
        self.settled();
        for t in std::fs::read_dir(&self.trace).unwrap().flatten() {
            std::fs::remove_file(t.path()).unwrap();
        }
        let demo = self.s.repo_path(&DEMO);
        let repos = demo.ancestors().nth(2).unwrap();
        let before = object_files(repos);
        let old_refs = ref_files(repos);
        f();
        self.settled();
        let new: Vec<PathBuf> = object_files(repos).difference(&before).cloned().collect();
        assert!(!new.is_empty(), "{what}: nothing was written");
        let packs = new
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "pack"))
            .count();
        // Refs are synced, too, but by other processes, which must not make
        // up for objects.
        let all = self.processes();
        assert_eq!(packs > 0, kept, "{what}: {new:?}\n{all:?}");
        let (refs, writers): (Vec<&Process>, Vec<&Process>) =
            all.iter().filter(|p| p.synced > 0).partition(|p| {
                matches!(
                    p.command.as_str(),
                    "update-ref" | "receive-pack" | "fetch" | "pack-refs"
                )
            });
        let synced: u64 = writers.iter().map(|p| p.synced).sum();
        assert!(
            synced >= new.len() as u64,
            "{what}: {} new files, {synced} synced by {writers:?}\n{new:?}\n{all:?}",
            new.len()
        );
        let mut moved = ref_files(repos);
        moved.retain(|path, content| old_refs.get(path) != Some(content));
        assert!(!moved.is_empty(), "{what}: no ref moved");
        let synced: u64 = refs
            .iter()
            .map(|p| match p.command.as_str() {
                "receive-pack" => p.synced - self.unasked,
                _ => p.synced,
            })
            .sum();
        assert!(
            synced >= moved.len() as u64,
            "{what}: {} files with refs, {synced} synced by {refs:?}\n{:?}",
            moved.len(),
            moved.keys()
        );
        for r in refs.iter().filter(|p| p.command == "update-ref") {
            for w in &writers {
                assert!(
                    w.end <= r.start || r.end <= w.start,
                    "{what}: a ref moved before its objects were synced\n{all:?}"
                );
            }
        }
    }

    /// No job is left that runs Git.
    fn settled(&self) {
        eventually(&self.s, "jobs still wait", || {
            self.s.db.query_one(
                "SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running') \
                    AND run_at <= now()",
            ) == "0"
        });
    }

    fn org_token(&self) -> String {
        let mut c = self.s.login("alice", PASSWORD);
        create_token(&mut c, "orgs", &["user:write"])
    }

    fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let r = api(&self.s, &self.alice, method, path, Some(body));
        assert!(r.status < 300, "{path}: {}", r.body);
        if r.body.is_empty() {
            Value::Null
        } else {
            r.json()
        }
    }

    /// A merge request of two commits on `branch`, made from the first
    /// commit, so that main has moved on.
    fn open(&self, branch: &str) -> (i64, String) {
        let root = self
            .git
            .ok(&self.w, &["rev-list", "--max-parents=0", "main"]);
        self.git
            .ok(&self.w, &["switch", "-q", "-c", branch, root.trim()]);
        commit(&self.git, &self.w, &format!("{branch}-1.txt"));
        let head = commit(&self.git, &self.w, &format!("{branch}-2.txt"));
        self.git.ok(&self.w, &["push", "-q", "origin", branch]);
        let body = json!({"source_branch": branch, "title": format!("Merge {branch}")});
        let n = self.call("POST", "/alice/demo/merge-requests", body)["number"]
            .as_i64()
            .unwrap();
        eventually(&self.s, "no first revision", || {
            mr(&self.s, &self.alice, n)["revisions"] == 1
        });
        (n, head)
    }
}

#[test]
fn conf_ops_14_pushed_objects_are_synced() {
    let w = World::start();
    let push = |branch: &str| w.git.ok(&w.w, &["push", "-q", "origin", branch]);
    commit(&w.git, &w.w, "small.txt");
    w.synced("a push stored loose", false, || {
        push("main");
    });
    // A larger one stays a pack, so it takes only a few syncs.
    for i in 0..30 {
        std::fs::write(w.w.join(format!("many-{i}.txt")), format!("{i}\n")).unwrap();
    }
    commit(&w.git, &w.w, "large.txt");
    w.synced("a push kept as a pack", true, || {
        push("main");
    });
}

#[test]
fn conf_ops_14_objects_of_server_side_merges_are_synced() {
    let w = World::start();
    commit(&w.git, &w.w, "main.txt");
    w.git.ok(&w.w, &["push", "-q", "origin", "main"]);
    for strategy in ["merge-commit", "squash", "rebase"] {
        let (n, head) = w.open(strategy);
        w.synced(strategy, false, || {
            let body = json!({"strategy": strategy, "expected_head_oid": head});
            w.call(
                "POST",
                &format!("/alice/demo/merge-requests/{n}/merge"),
                body,
            );
        });
        assert_eq!(mr(&w.s, &w.alice, n)["state"], "merged");
    }
}

#[test]
fn conf_ops_14_objects_of_other_operations_are_synced() {
    let w = World::start();
    commit(&w.git, &w.w, "main.txt");
    w.git.ok(&w.w, &["push", "-q", "origin", "main"]);

    for method in ["merge", "rebase"] {
        let (n, head) = w.open(&format!("update-{method}"));
        w.synced(method, false, || {
            let path = format!("/alice/demo/merge-requests/{n}/update-branch");
            w.call("POST", &path, json!({"method": method}));
            eventually(&w.s, "the branch wasn't updated", || {
                mr(&w.s, &w.alice, n)["head_oid"] != head.as_str()
            });
        });
    }

    let (n, head) = w.open("suggested");
    let file = "suggested-1.txt";
    let id = suggest(
        &w.s,
        &w.alice,
        n,
        file,
        (1, 1),
        "```suggestion\nBetter.\n```",
    );
    w.synced("a suggestion", false, || {
        let r = apply(
            &w.s,
            &w.alice,
            n,
            json!({"comments": [id], "expected_head_oid": head}),
        );
        assert!(r.status < 300, "{}", r.body);
    });

    // A fork and an import get their own copy of every object, as a pack,
    // and all their refs in one file.
    let r = w.s.client().api(
        "POST",
        "/api/v1/orgs",
        Some(&w.org_token()),
        Some(&json!({"name": "acme"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    w.synced("a fork", true, || {
        let to = json!({"namespace": "acme"});
        fork(&w.s, &w.alice, to, "/acme/demo/fork");
    });
    w.synced("an import", true, || {
        let url = format!("http://{}/alice/demo.git", w.s.addr);
        let from = json!({"namespace": "alice", "name": "imported", "url": url,
                          "username": "git", "password": w.alice});
        w.call("POST", "/import", from);
        eventually(&w.s, "the import didn't end", || {
            let r = api(&w.s, &w.alice, "GET", "/alice/imported/import", None);
            let state = r.json()["state"].clone();
            assert_ne!(state, "failed", "{}", r.body);
            state == "done"
        });
    });
}
