// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backup and restore, including hostile backups.

use std::path::Path;

use sha2::{Digest, Sha256};
use slath_tests::fixtures;
use slath_tests::http::{create_repo, submit};
use slath_tests::server::{DEMO, GitClient, Instance, PASSWORD, TestServer};

fn refs(git: &GitClient, repo: &Path) -> String {
    git.ok(repo, &["for-each-ref", "--format=%(objectname) %(refname)"])
}

fn counts(db: &slath_tests::server::TestDb) -> String {
    db.query_one(
        "SELECT (SELECT count(*) FROM users) || ' ' || (SELECT count(*) FROM organizations) \
         || ' ' || (SELECT count(*) FROM repositories) || ' ' || (SELECT count(*) FROM ssh_keys) \
         || ' ' || (SELECT count(*) FROM repo_collaborators)",
    )
}

/// A populated instance: users, an org, repositories with history, a
/// collaborator, and a deleted repository in the trash.
fn populated() -> (TestServer, tempfile::TempDir) {
    let s = TestServer::start();
    s.create_user("bob", PASSWORD, false);
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("tags", &src, &[]);
    git.ok(
        &src,
        &[
            "push",
            &s.url(&DEMO),
            "refs/heads/*:refs/heads/*",
            "refs/tags/*:refs/tags/*",
        ],
    );
    let mut a = s.login("alice", PASSWORD);
    let r = submit(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(r.status, 303);
    create_repo(&mut a, "acme", "tools", "public");
    let r = submit(
        &mut a,
        "/alice/demo/settings/access",
        "/alice/demo/settings/access",
        &[("username", "bob"), ("role", "write")],
    );
    assert_eq!(r.status, 303);
    create_repo(&mut a, "alice", "old", "private");
    let r = submit(
        &mut a,
        "/alice/old/settings/danger",
        "/alice/old/settings/danger",
        &[("confirm", "alice/old")],
    );
    assert_eq!(r.status, 303);
    (s, work)
}

fn backup(s: &TestServer, out: &Path) {
    let (ok, stdout, stderr) = s.slath(
        &[
            "backup",
            "create",
            "--output",
            out.to_str().unwrap(),
            "--output-format",
            "json",
        ],
        None,
    );
    assert!(ok, "backup failed: {stdout}{stderr}");
    crate::cli_schemas::validate("backup-create", &stdout);
}

#[test]
fn conf_ops_02_backup_during_push_restores_to_a_clean_instance() {
    let (s, work) = populated();
    let git = GitClient::new();
    let src = work.path().join("src");
    let main_before = git.ok(&src, &["rev-parse", "refs/heads/main"]);

    // The log of a CI job, and a file that isn't one.
    let run = "0190b3e2-7a1c-7d3e-8f00-000000000001";
    let logs = Path::new("ci/logs").join(run);
    let from = s.data_dir().join(&logs);
    std::fs::create_dir_all(&from).unwrap();
    for (name, text) in [("log", "it works\n"), ("index", "0123456789abcdef")] {
        std::fs::write(from.join(format!("{run}.{name}")), text).unwrap();
    }
    std::fs::write(from.join("notes.txt"), "not a log").unwrap();
    s.db.execute(&format!(
        "INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path,
             workflow_name, workflow_blob_oid, commit_oid, ref, event, trust, contexts, state)
         SELECT '{run}', id, 1, 'x', 'ci.yml', 'CI', repeat('a', 40), repeat('b', 40),
             'refs/heads/main', 'push', 'trusted', '{{}}', 'running'
           FROM repositories ORDER BY created_at LIMIT 1;
         INSERT INTO workflow_jobs (run_id, key, position, needs) VALUES ('{run}', 'a', 0, '{{}}');
         INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels,
             payload, strategy, continue_on_error, timeout_minutes)
         SELECT '{run}', id, 'a', repo_id, trust, 0, 'a', 'ci/CI/a', '{{linux}}', '{{}}', '{{}}',
             false, 1 FROM workflow_runs;
         INSERT INTO ci_artifacts (id, repo_id, run_id, job_id, name, sha256, size_bytes, expires_at)
         SELECT id, repo_id, run_id, id, 'build', repeat('c', 64), 1, now() + interval '1 day'
           FROM ci_jobs;
         INSERT INTO ci_caches (id, repo_id, trust, ref, key, version, sha256, size_bytes)
         SELECT id, repo_id, trust, ref, 'deps', repeat('d', 64), repeat('e', 64), 1
           FROM workflow_runs;"
    ));

    // Push new branches continuously while the backup runs.
    let url = s.url(&DEMO);
    let pusher_src = src.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop2 = stop.clone();
    let pusher = std::thread::spawn(move || {
        let git = GitClient::new();
        let mut n = 0;
        while !stop2.load(std::sync::atomic::Ordering::Relaxed) && n < 200 {
            let file = pusher_src.join(format!("concurrent-{n}.txt"));
            std::fs::write(&file, format!("{n}\n").repeat(1000)).unwrap();
            git.ok(&pusher_src, &["add", "."]);
            git.ok(
                &pusher_src,
                &["commit", "-q", "-m", &format!("concurrent {n}")],
            );
            git.ok(
                &pusher_src,
                &[
                    "push",
                    "-q",
                    &url,
                    &format!("HEAD:refs/heads/concurrent-{n}"),
                ],
            );
            n += 1;
        }
        n
    });
    // An agent context record: a row whose payload is an encrypted blob.
    let mut c = s.login("alice", PASSWORD);
    let api_token = slath_tests::http::create_token(&mut c, "ctx", &["repo:write"]);
    let r = s.client().api(
        "POST",
        "/api/v1/repos/alice/demo/context-records",
        Some(&api_token),
        Some(&serde_json::json!({
            "schema": "slath-context/1",
            "agent": {"name": "coder"},
            "summary": {"intent": "Kept in the backup"}
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let record = r.json()["id"].as_str().unwrap().to_owned();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("backup");
    backup(&s, &dir);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let pushed = pusher.join().unwrap();
    assert!(pushed > 0);

    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["counts"]["users"], 2);
    assert_eq!(manifest["counts"]["repositories"], 3);
    let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    let db_password =
        s.db.url
            .split("://")
            .nth(1)
            .unwrap()
            .split('@')
            .next()
            .unwrap()
            .split(':')
            .nth(1)
            .unwrap();
    assert!(
        !config.contains(&format!(":{db_password}@")),
        "the database password leaked: {config}"
    );
    assert!(config.contains("[database]"));
    assert!(!dir.join("instance.key").exists());

    let target = Instance::new("");
    let (ok, stdout, stderr) = target.slath(
        &[
            "backup",
            "restore",
            "--input",
            dir.to_str().unwrap(),
            "--output-format",
            "json",
        ],
        None,
    );
    assert!(ok, "restore failed: {stdout}{stderr}");
    let summary = crate::cli_schemas::validate("backup-restore", &stdout);
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["missing_keys"].as_array().unwrap().len(), 1);
    assert_eq!(counts(&target.db), counts(&s.db));
    let logs = target.dir.path().join("data").join(logs);
    let log = std::fs::read_to_string(logs.join(format!("{run}.log")));
    assert_eq!(log.unwrap(), "it works\n");
    assert!(logs.join(format!("{run}.index")).exists());
    assert!(!logs.join("notes.txt").exists());
    // The backup has neither artifacts nor caches, so nothing names any.
    let runs = "SELECT concat_ws(' ', (SELECT count(*) FROM ci_jobs),
             (SELECT count(*) FROM ci_artifacts), (SELECT count(*) FROM ci_caches))";
    assert_eq!(target.db.query_one(runs), "1 0 0");

    // The master key isn't in the backup: put it in place, as the docs say.
    std::fs::copy(
        s.data_dir().join("instance.key"),
        target.dir.path().join("data/instance.key"),
    )
    .unwrap();
    let t = target.start(&[]);
    // The context record is back and readable with that key.
    let r = t.client().api(
        "GET",
        &format!("/api/v1/repos/alice/demo/context-records/{record}"),
        Some(&api_token),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["summary"]["intent"], "Kept in the backup");
    // fsck is clean: database refs match Git.
    let (ok, stdout, stderr) = t.slath(&["fsck", "--output", "json"], None);
    assert!(ok, "fsck: {stdout}{stderr}");
    // Refs match the source for everything that existed before the backup,
    // and each restored concurrent branch matches what was pushed.
    let restored = refs(&git, &t.repo_path(&DEMO));
    let source = refs(&git, &s.repo_path(&DEMO));
    for line in restored.lines() {
        assert!(source.contains(line), "restored ref not in source: {line}");
    }
    assert!(restored.contains(&format!("{} refs/heads/main", main_before.trim())));
    assert!(restored.contains("refs/tags/"));
    // The restored instance works: sign in, clone, and see permissions.
    let mut a = t.login("alice", PASSWORD);
    assert_eq!(a.get("/alice/demo").status, 200);
    let mut b = t.login("bob", PASSWORD);
    assert_eq!(
        b.get("/alice/demo").status,
        200,
        "collaborator access survived"
    );
    assert_eq!(t.client().get("/alice/demo").status, 404, "still private");
    assert_eq!(t.client().get("/acme/tools").status, 200);
    let clone = work.path().join("clone");
    let mut tr = t;
    tr.token = s.token.clone();
    git.ok(
        work.path(),
        &[
            "clone",
            "-q",
            "--mirror",
            &tr.url(&DEMO),
            clone.to_str().unwrap(),
        ],
    );
    git.ok(&clone, &["fsck", "--strict", "--no-dangling"]);
    // The deleted repository is back in the trash and can be restored.
    let trash = tr.data_dir().join("trash");
    assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 1);
    // Restoring repository config: Slath's own, not anything from the backup.
    let cfg = std::fs::read_to_string(tr.repo_path(&DEMO).join("config")).unwrap();
    assert!(
        cfg.contains("fsckObjects = true") || cfg.contains("fsckobjects = true"),
        "{cfg}"
    );
}

/// Writes `data` at `rel` inside the backup and lists it in the manifest
/// with a correct checksum (an attacker who controls the backup can do that).
fn plant(dir: &Path, rel: &str, data: &[u8]) {
    let path = dir.join(rel);
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::write(&path, data);
    list(dir, rel, data);
}

fn list(dir: &Path, rel: &str, data: &[u8]) {
    let mpath = dir.join("manifest.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&mpath).unwrap()).unwrap();
    let sum: String = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    m["files"][rel] = serde_json::Value::String(sum);
    std::fs::write(&mpath, serde_json::to_vec(&m).unwrap()).unwrap();
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

/// Restoring a tampered backup fails before anything is written.
fn assert_refused(original: &Path, tamper: impl FnOnce(&Path), expect: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    copy_tree(original, &dir);
    tamper(&dir);
    let target = Instance::new("");
    let (ok, stdout, stderr) = target.slath(
        &["backup", "restore", "--input", dir.to_str().unwrap()],
        None,
    );
    assert!(!ok, "{expect}: restore succeeded: {stdout}");
    assert!(stderr.contains(expect), "{expect}: {stderr}");
    assert_eq!(
        target
            .db
            .query_one("SELECT count(*)::text FROM pg_tables WHERE schemaname = 'public'"),
        "0",
        "{expect}: the database was touched"
    );
    let repos = target.dir.path().join("data/repos");
    assert!(
        !repos.exists() || std::fs::read_dir(&repos).unwrap().next().is_none(),
        "{expect}: repositories were written"
    );
    assert!(!Path::new("/tmp/slath-pwned").exists());
}

#[test]
fn conf_sec_01_hostile_backups_are_refused() {
    let s = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    git.ok(&src, &["push", &s.url(&DEMO), "refs/heads/*:refs/heads/*"]);
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("good");
    backup(&s, &dir);
    let id = s.db.query_one("SELECT id::text FROM repositories LIMIT 1");
    let repo = format!("repos/{id}.git");

    // Repository config and hooks never come from a backup.
    let evil_config = b"[core]\n\tfsmonitor = touch /tmp/slath-pwned\n\tsshCommand = touch /tmp/slath-pwned\n\thooksPath = /tmp\n[include]\n\tpath = /etc/passwd\n[uploadpack]\n\tpackObjectsHook = touch /tmp/slath-pwned\n";
    assert_refused(
        &dir,
        |d| plant(d, &format!("{repo}/config"), evil_config),
        "unexpected file",
    );
    assert_refused(
        &dir,
        |d| {
            plant(
                d,
                &format!("{repo}/hooks/post-receive"),
                b"#!/bin/sh\ntouch /tmp/slath-pwned\n",
            )
        },
        "unexpected file",
    );
    assert_refused(
        &dir,
        |d| plant(d, &format!("{repo}/objects/info/alternates"), b"/etc\n"),
        "unexpected file",
    );
    // Path traversal and absolute paths in the manifest.
    for bad in [
        "../../etc/cron.d/x",
        "/abs/path",
        "db/../../x.copy",
        "repos/../../x",
        "repos/x.git/refs/heads/main",
    ] {
        assert_refused(&dir, |d| list(d, bad, b"x"), "backup");
    }
    // Links and unlisted files.
    assert_refused(
        &dir,
        |d| std::os::unix::fs::symlink("/etc", d.join(format!("{repo}/refs/evil"))).unwrap(),
        "symbolic link",
    );
    assert_refused(
        &dir,
        |d| {
            std::fs::hard_link(
                d.join("config.toml"),
                d.join(format!("{repo}/refs/heads/hard")),
            )
            .unwrap();
        },
        "hard link",
    );
    assert_refused(
        &dir,
        |d| std::fs::write(d.join("extra.sh"), "x").unwrap(),
        "doesn't list",
    );
    // Tampered data.
    assert_refused(
        &dir,
        |d| {
            let p = d.join("db/users.copy");
            let mut data = std::fs::read(&p).unwrap();
            data.extend_from_slice(b"forged\n");
            std::fs::write(p, data).unwrap();
        },
        "checksum mismatch",
    );
    // A data file for a table the manifest doesn't declare.
    assert_refused(&dir, |d| plant(d, "db/evil.copy", b""), "unlisted table");

    // Ref lists belong only to reftable repositories, in backups of the
    // format that can hold them, and are checked line by line.
    assert_refused(
        &dir,
        |d| plant(d, &format!("repos/{id}.refs"), b""),
        "unexpected file",
    );
    assert_refused(&dir, |d| as_reftable(d, &id, 1, true), "can't hold");
    assert_refused(&dir, |d| as_reftable(d, &id, 2, true), "unexpected file");
    assert_refused(&dir, |d| as_reftable(d, &id, 2, false), "is missing");
    let main = git.ok(&src, &["rev-parse", "refs/heads/main"]);
    for bad in [
        format!("{} refs/heads/../../etc\n", main.trim()),
        format!("{} HEAD\n", main.trim()),
        "not-an-object-id refs/heads/main\n".to_owned(),
        format!("{} refs/heads/main", main.trim()),
    ] {
        assert_refused(
            &dir,
            |d| {
                as_reftable(d, &id, 2, false);
                plant(d, &format!("repos/{id}.refs"), bad.as_bytes());
            },
            "ref list",
        );
    }
}

/// Turns the backup's entry for repository `id` into a reftable one with
/// the given backup format, removing its ref files unless `keep_ref_files`.
fn as_reftable(dir: &Path, id: &str, format: u32, keep_ref_files: bool) {
    let mpath = dir.join("manifest.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&mpath).unwrap()).unwrap();
    m["format"] = format.into();
    for r in m["repositories"].as_array_mut().unwrap() {
        if r["id"] == id {
            r["ref_format"] = "reftable".into();
        }
    }
    if !keep_ref_files {
        let prefix = format!("repos/{id}.git/");
        let files = m["files"].as_object_mut().unwrap();
        let refs: Vec<String> = files
            .keys()
            .filter(|k| {
                k.strip_prefix(&prefix)
                    .is_some_and(|r| r == "packed-refs" || r.starts_with("refs/"))
            })
            .cloned()
            .collect();
        for k in refs {
            files.remove(&k);
            std::fs::remove_file(dir.join(&k)).unwrap();
        }
    }
    std::fs::write(&mpath, serde_json::to_vec(&m).unwrap()).unwrap();
}

/// A repository with the reftable ref format (Git 3.0's default for new
/// repositories) goes through a backup and a restore with every ref, and
/// Slath's pushes work in it; a backup of files repositories keeps the
/// first format, which earlier versions restore.
#[test]
fn conf_ops_13_reftable_repositories_round_trip_through_backup() {
    let s = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("tags", &src, &[]);
    git.ok(
        &src,
        &[
            "push",
            &s.url(&DEMO),
            "refs/heads/*:refs/heads/*",
            "refs/tags/*:refs/tags/*",
        ],
    );
    let out = tempfile::tempdir().unwrap();
    let manifest = |dir: &Path| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap()
    };

    let files = out.path().join("files");
    backup(&s, &files);
    let m = manifest(&files);
    assert_eq!(m["format"], 1);
    assert!(
        m["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("ref_format").is_none()),
        "{m}"
    );

    // Convert the repository in place, then push through Slath into it.
    let repo = s.repo_path(&DEMO);
    git.ok(&repo, &["refs", "migrate", "--ref-format=reftable"]);
    assert_eq!(
        git.ok(&repo, &["rev-parse", "--show-ref-format"]).trim(),
        "reftable"
    );
    std::fs::write(src.join("after.txt"), "after\n").unwrap();
    git.ok(&src, &["add", "."]);
    git.ok(&src, &["commit", "-q", "-m", "after the migration"]);
    git.ok(&src, &["push", &s.url(&DEMO), "HEAD:refs/heads/after"]);
    let source = refs(&git, &repo);
    assert!(source.contains(" refs/heads/after\n"), "{source}");

    let dir = out.path().join("reftable");
    backup(&s, &dir);
    let m = manifest(&dir);
    assert_eq!(m["format"], 2);
    let id =
        s.db.query_one("SELECT id::text FROM repositories WHERE name = 'demo'");
    let entry = m["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    assert_eq!(entry["ref_format"], "reftable");
    assert!(dir.join(format!("repos/{id}.refs")).is_file());
    assert!(!dir.join(format!("repos/{id}.git/refs")).exists());
    assert!(!dir.join(format!("repos/{id}.git/reftable")).exists());

    let target = Instance::new("");
    let (ok, stdout, stderr) = target.slath(
        &[
            "backup",
            "restore",
            "--input",
            dir.to_str().unwrap(),
            "--output-format",
            "json",
        ],
        None,
    );
    assert!(ok, "restore failed: {stdout}{stderr}");
    std::fs::copy(
        s.data_dir().join("instance.key"),
        target.dir.path().join("data/instance.key"),
    )
    .unwrap();
    let mut t = target.start(&[]);
    let restored = t.repo_path(&DEMO);
    assert_eq!(
        git.ok(&restored, &["rev-parse", "--show-ref-format"])
            .trim(),
        "reftable"
    );
    assert_eq!(refs(&git, &restored), source);
    let (ok, stdout, stderr) = t.slath(&["fsck", "--output", "json"], None);
    assert!(ok, "fsck: {stdout}{stderr}");
    t.token = s.token.clone();
    let clone = work.path().join("clone");
    git.ok(
        work.path(),
        &[
            "clone",
            "-q",
            "--mirror",
            &t.url(&DEMO),
            clone.to_str().unwrap(),
        ],
    );
    git.ok(&clone, &["fsck", "--strict", "--no-dangling"]);
}

/// Backups never contain the master key. If a restore finds another one, as
/// Compose creates a new one for each installation, it says so, and so does
/// `slath doctor` until the right key is in place.
#[test]
fn conf_ops_02_a_restore_names_the_master_key_it_needs() {
    let s = TestServer::start();
    let mut a = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut a, "ctx", &["repo:write"]);
    let r = s.client().api(
        "POST",
        "/api/v1/repos/alice/demo/context-records",
        Some(&token),
        Some(&serde_json::json!({
            "schema": "slath-context/1",
            "agent": {"name": "coder"},
            "summary": {"intent": "Encrypted with the master key"}
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let id = s.db.query_one("SELECT key_id FROM encryption_keys");
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("b");
    backup(&s, &dir);

    let target = Instance::new("");
    let key = target.dir.path().join("data/instance.key");
    std::fs::create_dir_all(key.parent().unwrap()).unwrap();
    let args = ["admin", "gen-key", "--output", key.to_str().unwrap()];
    let (ok, _, stderr) = target.slath(&args, None);
    assert!(ok, "{stderr}");
    let args = ["backup", "restore", "--input", dir.to_str().unwrap()];
    let (ok, stdout, stderr) = target.slath(&args, None);
    assert!(ok, "restore failed: {stdout}{stderr}");
    assert!(
        stderr.contains("warning: this master key is missing"),
        "{stderr}"
    );
    assert!(stderr.contains(&id), "{stderr}");
    let doctor = || {
        let (_, stdout, _) = target.slath(&["doctor", "--output", "json"], None);
        let found: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let checks = found["checks"].as_array().unwrap().iter();
        let mut keys = checks.filter(|c| c["code"] == "keys.missing");
        keys.next().unwrap().clone()
    };
    let found = doctor();
    assert_eq!(found["status"], "fail", "{found}");
    assert!(found["detail"].as_str().unwrap().contains(&id), "{found}");

    std::fs::copy(s.data_dir().join("instance.key"), &key).unwrap();
    assert_eq!(doctor()["status"], "ok");
}

#[test]
fn conf_ops_02_restore_needs_an_empty_target() {
    let s = TestServer::start();
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("b");
    backup(&s, &dir);
    // Into the running instance itself: refused, nothing changes.
    let before = counts(&s.db);
    let (ok, _, stderr) = s.slath(
        &["backup", "restore", "--input", dir.to_str().unwrap()],
        None,
    );
    assert!(!ok);
    assert!(stderr.contains("not empty"), "{stderr}");
    assert_eq!(counts(&s.db), before);
    // A second backup into the same directory is refused too.
    let (ok, _, stderr) = s.slath(
        &["backup", "create", "--output", dir.to_str().unwrap()],
        None,
    );
    assert!(!ok);
    assert!(stderr.contains("not empty"), "{stderr}");
}

/// Scheduled backups: with the day shortened to two seconds, they
/// run while pushes happen, retention keeps the newest `keep`, the newest
/// restores, and a failure is reported.
#[test]
fn conf_ops_12_scheduled_backups_run_keep_the_newest_and_report_failures() {
    use std::os::unix::fs::PermissionsExt;
    let s = TestServer::start_opts(
        &[DEMO],
        "[backup]\nschedule = \"03:00\"\nkeep = 2\n",
        &[("SLATH_TEST_BACKUP_INTERVAL", "2")],
    );
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    let dir = s.data_dir().join("backups");
    let scheduled = || -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&dir)
            .map(|d| {
                d.flatten()
                    // Complete backups only (one may be cut short by the stop).
                    .filter(|e| e.path().join("manifest.json").is_file())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.starts_with("scheduled-"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };
    // Pushes while the schedule runs; an unrelated directory stays.
    std::fs::create_dir_all(dir.join("keep-me")).unwrap();
    let start = std::time::Instant::now();
    let mut runs = 0;
    while runs < 3 {
        git.ok(
            &src,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("push {runs}"),
            ],
        );
        git.ok(&src, &["push", "-q", &s.url(&DEMO), "HEAD:refs/heads/main"]);
        let last = s.db.query_one(
            "SELECT coalesce((SELECT value->>'at' FROM instance_settings WHERE key = 'scheduled_backup'), '')",
        );
        if !last.is_empty() {
            runs = s.log().matches("scheduled backup written").count();
        }
        assert!(start.elapsed().as_secs() < 60, "{}", s.log());
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let kept = scheduled();
    assert!(kept.len() <= 2 && !kept.is_empty(), "{kept:?}");
    assert!(dir.join("keep-me").is_dir());

    // A failing backup is recorded and reported.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let start = std::time::Instant::now();
    while !s.log().contains("the scheduled backup failed") {
        assert!(start.elapsed().as_secs() < 30, "{}", s.log());
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (_, out, _) = s.slath(&["doctor", "--output", "json"], None);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let failed = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "backup.failed")
        .unwrap();
    assert_eq!(failed["status"], "fail", "{v}");

    // The newest restores to a clean instance (with the server stopped, so
    // no further run prunes it meanwhile).
    let mut s = s;
    s.stop();
    let kept = scheduled();
    assert!(kept.len() <= 2 && !kept.is_empty(), "{kept:?}");
    let newest = dir.join(kept.last().unwrap());
    let target = Instance::new("");
    let (ok, out, err) = target.slath(
        &["backup", "restore", "--input", newest.to_str().unwrap()],
        None,
    );
    assert!(ok, "{out}{err}");
    assert_eq!(
        target
            .db
            .query_one("SELECT count(*)::text FROM repositories"),
        "1"
    );
}
