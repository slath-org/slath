// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository maintenance: the geometric strategy after pushes, full
//! repacks on their schedule (GIT-13), size and health accounting, soft
//! quota.

use std::path::Path;
use std::time::{Duration, Instant};

use slath_tests::server::{DEMO, GitClient, TestServer};

/// Commits and pushes `n` small changes, one push each.
fn push_many(git: &GitClient, src: &Path, url: &str, n: usize) {
    for i in 0..n {
        std::fs::write(src.join("counter.txt"), format!("{i}\n")).unwrap();
        git.ok(src, &["commit", "-q", "-am", &format!("change {i}")]);
        git.ok(src, &["push", "-q", url, "HEAD:refs/heads/main"]);
    }
}

fn wait_for(s: &TestServer, sql: &str, want: &str) {
    let start = Instant::now();
    loop {
        if s.db.query_one(sql) == want {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out waiting for {sql} = {want}\n{}",
            s.log()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn setup(s: &TestServer) -> (GitClient, tempfile::TempDir) {
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    std::fs::create_dir(&src).unwrap();
    git.ok(&src, &["init", "-q"]);
    std::fs::write(src.join("counter.txt"), "start\n").unwrap();
    git.ok(&src, &["add", "."]);
    git.ok(&src, &["commit", "-q", "-m", "start"]);
    git.ok(&src, &["push", "-q", &s.url(&DEMO), "HEAD:refs/heads/main"]);
    (git, work)
}

#[test]
fn conf_git_13_a_deep_repack_after_fifty_pushes_keeps_internal_refs() {
    let s = TestServer::start();
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    let repo = s.repo_path(&DEMO);

    // A commit reachable only from refs/slath/*: pushed to a branch, the
    // branch deleted, then pinned by an internal ref.
    git.ok(&src, &["checkout", "-q", "-b", "side"]);
    std::fs::write(src.join("side.txt"), "only internal\n").unwrap();
    git.ok(&src, &["add", "."]);
    git.ok(&src, &["commit", "-q", "-m", "side"]);
    let side = git.ok(&src, &["rev-parse", "HEAD"]).trim().to_owned();
    git.ok(&src, &["push", "-q", &s.url(&DEMO), "HEAD:refs/heads/side"]);
    git.ok(&src, &["push", "-q", &s.url(&DEMO), ":refs/heads/side"]);
    git.ok(&repo, &["update-ref", "refs/slath/keep", &side]);
    git.ok(&src, &["checkout", "-q", "main"]);

    // A control object nothing references.
    let orphan = git
        .cmd(&repo)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(b"unreferenced\n")?;
            c.wait_with_output()
        })
        .unwrap();
    let orphan = String::from_utf8(orphan.stdout).unwrap().trim().to_owned();

    assert_eq!(
        s.db.query_one("SELECT pushes_since_maintenance::text FROM repositories"),
        "3"
    );
    push_many(&git, &src, &s.url(&DEMO), 46);
    // Age every object past the prune grace period, so only reachability
    // decides what stays.
    let status = std::process::Command::new("find")
        .arg(repo.join("objects"))
        .args([
            "-type",
            "f",
            "-exec",
            "touch",
            "-d",
            "30 days ago",
            "{}",
            "+",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    // A full repack is due: it removes what nothing reaches.
    s.db.execute("UPDATE repositories SET deep_repacked_at = now() - interval '60 days'");
    push_many(&git, &src, &s.url(&DEMO), 1);
    wait_for(&s, "SELECT maintenance_runs::text FROM repositories", "1");
    assert_eq!(
        s.db.query_one("SELECT health->>'result' FROM repositories"),
        "deep"
    );
    let gone = git
        .cmd(&repo)
        .args(["cat-file", "-e", &orphan])
        .status()
        .unwrap();
    assert!(!gone.success(), "the unreferenced object was not pruned");

    // Packed, and nothing reachable was pruned.
    let counts = git.ok(&repo, &["count-objects", "-v"]);
    assert!(
        counts.contains("count: 0\n"),
        "loose objects remain:\n{counts}"
    );
    git.ok(&repo, &["cat-file", "-e", &format!("{side}^{{tree}}")]);
    git.ok(&repo, &["fsck", "--connectivity-only", "--no-dangling"]);
    assert_eq!(
        s.db.query_one("SELECT pushes_since_maintenance::text FROM repositories"),
        "0"
    );
    let size: u64 =
        s.db.query_one("SELECT size_bytes::text FROM repositories")
            .parse()
            .unwrap();
    assert!(size > 0);
    assert_eq!(
        s.db.query_one(
            "SELECT count(*)::text FROM jobs WHERE kind = 'repo.maintenance' AND state = 'done'"
        ),
        "1"
    );
}

#[test]
fn maintenance_never_overlaps_on_one_repository() {
    let s = TestServer::start();
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    // Another run holds the lease.
    s.db.execute("UPDATE repositories SET maintenance_lease_until = now() + interval '1 hour'");
    push_many(&git, &src, &s.url(&DEMO), 50);
    wait_for(
        &s,
        "SELECT count(*)::text FROM jobs WHERE kind = 'repo.maintenance' AND state = 'done'",
        "1",
    );
    // The job saw the lease and did nothing.
    assert_eq!(
        s.db.query_one("SELECT maintenance_runs::text FROM repositories"),
        "0"
    );
    assert_eq!(
        s.db.query_one("SELECT (maintained_at IS NULL)::text FROM repositories"),
        "true"
    );
    // Further pushes don't queue a second job while the first one's run is
    // still the current one.
    push_many(&git, &src, &s.url(&DEMO), 3);
    assert_eq!(
        s.db.query_one("SELECT count(*)::text FROM jobs WHERE kind = 'repo.maintenance'"),
        "1"
    );
}

#[test]
fn pushes_record_size_and_warn_over_the_soft_quota() {
    let s = TestServer::start_full(&[DEMO], "[limits]\nrepo_soft_quota_bytes = 1\n");
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    std::fs::create_dir(&src).unwrap();
    git.ok(&src, &["init", "-q"]);
    std::fs::write(src.join("data.txt"), "x".repeat(10_000)).unwrap();
    git.ok(&src, &["add", "."]);
    git.ok(&src, &["commit", "-q", "-m", "data"]);
    let out = git
        .cmd(&src)
        .args(["push", &s.url(&DEMO), "HEAD:refs/heads/main"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("more than its soft quota of 1 bytes"),
        "{stderr}"
    );
    let size: u64 =
        s.db.query_one("SELECT size_bytes::text FROM repositories")
            .parse()
            .unwrap();
    assert!(size > 0);

    // Without a quota, no warning.
    let s = TestServer::start();
    let (git2, work2) = setup(&s);
    let src2 = work2.path().join("src");
    std::fs::write(src2.join("counter.txt"), "more\n").unwrap();
    git2.ok(&src2, &["commit", "-q", "-am", "more"]);
    let out = git2
        .cmd(&src2)
        .args(["push", &s.url(&DEMO), "HEAD:refs/heads/main"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("quota"));
}

#[test]
fn pushes_during_maintenance_succeed() {
    let s = TestServer::start();
    let (git, _work) = setup(&s);
    let url = s.url(&DEMO);
    // Several clients push to their own branches at once, well past the 50
    // pushes that start maintenance, so gc runs while pushes arrive. A push
    // whose quarantine meets gc's cleanup would be refused.
    let clients: Vec<_> = (0..4)
        .map(|n| {
            let url = url.clone();
            std::thread::spawn(move || {
                let git = GitClient::new();
                let d = tempfile::tempdir().unwrap();
                let w = d.path();
                git.ok(w, &["init", "-q", "-b", "main"]);
                let branch = format!("HEAD:refs/heads/c{n}");
                for i in 0..30 {
                    std::fs::write(w.join(format!("{n}.txt")), format!("{n} {i}\n")).unwrap();
                    git.ok(w, &["add", "."]);
                    git.ok(w, &["commit", "-q", "-m", &format!("push {i}")]);
                    git.ok(w, &["push", "-q", &url, &branch]);
                }
            })
        })
        .collect();
    for c in clients {
        c.join().unwrap();
    }
    wait_for(
        &s,
        "SELECT (count(*) > 0)::text FROM jobs WHERE kind = 'repo.maintenance' AND state = 'done'",
        "true",
    );
    git.ok(&s.repo_path(&DEMO), &["fsck", "--no-dangling"]);
}

/// The files of the object store: names under `objects/pack`, and the
/// commit-graph chain's graph files.
fn pack_files(repo: &Path) -> Vec<String> {
    std::fs::read_dir(repo.join("objects/pack"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// The Bloom filter version of each graph of the split commit-graph
/// (`BDAT` chunk's first word); `None` for a graph without filters.
fn bloom_versions(repo: &Path) -> Vec<Option<u32>> {
    let dir = repo.join("objects/info/commit-graphs");
    let chain =
        std::fs::read_to_string(dir.join("commit-graph-chain")).expect("a split commit-graph");
    chain
        .lines()
        .map(|h| {
            let g = std::fs::read(dir.join(format!("graph-{h}.graph"))).unwrap();
            assert_eq!(&g[..4], b"CGPH");
            let chunks = usize::from(g[6]);
            (0..chunks).find_map(|i| {
                let at = 8 + i * 12;
                (&g[at..at + 4] == b"BDAT").then(|| {
                    let off =
                        usize::try_from(u64::from_be_bytes(g[at + 4..at + 12].try_into().unwrap()))
                            .unwrap();
                    u32::from_be_bytes(g[off..off + 4].try_into().unwrap())
                })
            })
        })
        .collect()
}

#[test]
fn conf_git_13_regular_maintenance_writes_bitmaps_and_bloom_filters() {
    let s = TestServer::start();
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    let repo = s.repo_path(&DEMO);
    push_many(&git, &src, &s.url(&DEMO), 49);
    wait_for(&s, "SELECT maintenance_runs::text FROM repositories", "1");
    assert_eq!(
        s.db.query_one("SELECT health->>'result' FROM repositories"),
        "ran",
        "{}",
        s.log()
    );
    let files = pack_files(&repo);
    assert!(files.iter().any(|f| f == "multi-pack-index"), "{files:?}");
    assert!(
        files
            .iter()
            .any(|f| f.starts_with("multi-pack-index-") && f.ends_with(".bitmap")),
        "{files:?}"
    );
    let versions = bloom_versions(&repo);
    assert!(!versions.is_empty());
    assert!(versions.iter().all(|v| *v == Some(2)), "{versions:?}");
    // The health record says the same.
    assert_eq!(
        s.db.query_one(
            "SELECT concat_ws(' ', health->>'bitmap', ((health->>'loose_objects')::bigint = 0)::text, \
             ((health->>'refs')::bigint >= 1)::text, (health->>'commit_graph_age_s' IS NOT NULL)::text) FROM repositories"
        ),
        "true true true true"
    );
    // Served as before: full and partial clones, and a push.
    let d = tempfile::tempdir().unwrap();
    for (i, filter) in [
        "",
        "--filter=blob:none",
        "--filter=blob:limit=1",
        "--filter=tree:0",
    ]
    .iter()
    .enumerate()
    {
        let dir = d.path().join(format!("c{i}"));
        let mut args = vec!["clone", "-q"];
        if !filter.is_empty() {
            args.push(filter);
        }
        let url = s.url(&DEMO);
        args.extend([url.as_str(), dir.to_str().unwrap()]);
        git.ok(d.path(), &args);
    }
    push_many(&git, &src, &s.url(&DEMO), 1);
    git.ok(&repo, &["fsck", "--connectivity-only", "--no-dangling"]);
}

#[test]
fn conf_git_13_a_deep_repack_keeps_forks_and_recent_unreachable_objects() {
    let s = TestServer::start();
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    let repo = s.repo_path(&DEMO);
    push_many(&git, &src, &s.url(&DEMO), 5);
    // A fork that hardlinks the parent's packs.
    let mut alice = s.login("alice", slath_tests::server::PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "fork", &["repo:write"]);
    let r = s.client().api(
        "POST",
        "/api/v1/repos/alice/demo/forks",
        Some(&token),
        Some(&serde_json::json!({"namespace": "alice", "name": "copy"})),
    );
    assert_eq!(r.status, 202, "{}", r.body);
    wait_for(
        &s,
        "SELECT count(*)::text FROM repositories WHERE state = 'active'",
        "2",
    );
    // A recent unreachable object: kept, in a cruft pack.
    git.ok(&src, &["checkout", "-q", "-b", "gone"]);
    std::fs::write(src.join("gone.txt"), "soon unreachable\n").unwrap();
    git.ok(&src, &["add", "."]);
    git.ok(&src, &["commit", "-q", "-m", "gone"]);
    let gone = git.ok(&src, &["rev-parse", "HEAD"]).trim().to_owned();
    git.ok(&src, &["push", "-q", &s.url(&DEMO), "HEAD:refs/heads/gone"]);
    git.ok(&src, &["push", "-q", &s.url(&DEMO), ":refs/heads/gone"]);
    git.ok(&src, &["checkout", "-q", "main"]);
    // Reflogs would keep it reachable.
    git.ok(&repo, &["reflog", "expire", "--expire=now", "--all"]);
    let parent =
        s.db.query_one("SELECT id::text FROM repositories WHERE name = 'demo'");
    s.db.execute(&format!(
        "UPDATE repositories SET deep_repacked_at = now() - interval '60 days' WHERE id = '{parent}'"
    ));
    let runs = format!("SELECT maintenance_runs::text FROM repositories WHERE id = '{parent}'");
    let before = s.db.query_one(&runs);
    // 8 pushes so far: 42 more start maintenance.
    push_many(&git, &src, &s.url(&DEMO), 42);
    wait_for(&s, &runs, &(before.parse::<i32>().unwrap() + 1).to_string());
    assert_eq!(
        s.db.query_one(&format!(
            "SELECT health->>'result' FROM repositories WHERE id = '{parent}'"
        )),
        "deep",
        "{}",
        s.log()
    );
    assert!(pack_files(&repo).iter().any(|f| f.ends_with(".mtimes")));
    git.ok(&repo, &["cat-file", "-e", &gone]);
    assert_ne!(
        s.db.query_one(&format!(
            "SELECT health->>'cruft_bytes' FROM repositories WHERE id = '{parent}'"
        )),
        "0"
    );
    git.ok(&repo, &["fsck", "--connectivity-only", "--no-dangling"]);
    // The fork's hardlinked packs survive the parent's repack.
    let fork = s.repo_path(&slath_tests::server::TestRepo {
        namespace: "alice",
        name: "copy",
    });
    git.ok(&fork, &["fsck", "--connectivity-only", "--no-dangling"]);
    let d = tempfile::tempdir().unwrap();
    let url = s.url(&slath_tests::server::TestRepo {
        namespace: "alice",
        name: "copy",
    });
    git.ok(d.path(), &["clone", "-q", &url, "c"]);
    // A fork made after the repack links the new packs.
    let r = s.client().api(
        "POST",
        "/api/v1/repos/alice/demo/forks",
        Some(&token),
        Some(&serde_json::json!({"namespace": "alice", "name": "later"})),
    );
    assert_eq!(r.status, 202, "{}", r.body);
    wait_for(
        &s,
        "SELECT count(*)::text FROM repositories WHERE state = 'active'",
        "3",
    );
    let later = s.repo_path(&slath_tests::server::TestRepo {
        namespace: "alice",
        name: "later",
    });
    git.ok(&later, &["fsck", "--connectivity-only", "--no-dangling"]);
}

#[test]
fn conf_git_13_maintenance_stays_within_its_time_limit() {
    let s = TestServer::start_full(&[DEMO], "[limits]\nrepo_maintenance_timeout = \"1ms\"\n");
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    let repo = s.repo_path(&DEMO);
    s.db.execute("UPDATE repositories SET deep_repacked_at = now() - interval '60 days'");
    push_many(&git, &src, &s.url(&DEMO), 49);
    wait_for(&s, "SELECT maintenance_runs::text FROM repositories", "1");
    assert_eq!(
        s.db.query_one("SELECT health->>'result' FROM repositories"),
        "failed"
    );
    // Nothing was lost, and the next run is a full repack again.
    git.ok(&repo, &["fsck", "--connectivity-only", "--no-dangling"]);
    assert_eq!(
        s.db.query_one(
            "SELECT (deep_repacked_at < now() - interval '30 days')::text FROM repositories"
        ),
        "true"
    );
}

#[test]
fn conf_git_13_forks_and_clones_work_while_packs_are_replaced() {
    let s = TestServer::start();
    let (git, work) = setup(&s);
    let src = work.path().join("src");
    push_many(&git, &src, &s.url(&DEMO), 20);
    let repo = s.repo_path(&DEMO);
    let mut alice = s.login("alice", slath_tests::server::PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "fork", &["repo:write"]);
    // Packs come and go the whole time, as a repack leaves them.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = {
        let (repo, stop) = (repo.clone(), std::sync::Arc::clone(&stop));
        std::thread::spawn(move || {
            let git = GitClient::new();
            let mut i = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let args: &[&str] = if i % 2 == 0 {
                    &[
                        "repack",
                        "-a",
                        "-d",
                        "-q",
                        "--write-midx",
                        "--write-bitmap-index",
                    ]
                } else {
                    &["repack", "-d", "-q", "--geometric=2", "--write-midx"]
                };
                git.ok(&repo, args);
                i += 1;
            }
        })
    };
    let d = tempfile::tempdir().unwrap();
    for n in 0..3 {
        let r = s.client().api(
            "POST",
            "/api/v1/repos/alice/demo/forks",
            Some(&token),
            Some(&serde_json::json!({"namespace": "alice", "name": format!("copy{n}")})),
        );
        assert_eq!(r.status, 202, "{}", r.body);
        git.ok(
            d.path(),
            &[
                "clone",
                "-q",
                "--filter=blob:none",
                &s.url(&DEMO),
                &format!("c{n}"),
            ],
        );
    }
    wait_for(
        &s,
        "SELECT count(*)::text FROM repositories WHERE state = 'active'",
        "4",
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().unwrap();
    for n in 0..3 {
        let name: &'static str = Box::leak(format!("copy{n}").into_boxed_str());
        let fork = s.repo_path(&slath_tests::server::TestRepo {
            namespace: "alice",
            name,
        });
        git.ok(&fork, &["fsck", "--connectivity-only", "--no-dangling"]);
        assert_eq!(
            git.ok(&fork, &["rev-parse", "refs/heads/main"]),
            git.ok(&repo, &["rev-parse", "refs/heads/main"])
        );
    }
}
