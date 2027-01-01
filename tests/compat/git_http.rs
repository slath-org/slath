// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Clone, fetch, and push over smart HTTP with protocol v0 and v2.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use slath_tests::fixtures;
use slath_tests::server::{DEMO, GitClient, TestServer};

/// `<oid> <ref>` lines for branches and tags.
fn heads_and_tags(git: &GitClient, repo: &Path) -> String {
    git.ok(
        repo,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads",
            "refs/tags",
        ],
    )
}

fn fsck_strict(git: &GitClient, bare: &Path) {
    git.ok(bare, &["fsck", "--strict", "--no-dangling"]);
}

fn round_trip(protocol: &str) {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("tags", &src, &[]);
    let proto = format!("protocol.version={protocol}");
    let url = server.url(&DEMO);

    // Push every branch and tag of the fixture.
    git.ok(
        &src,
        &[
            "-c",
            &proto,
            "push",
            &url,
            "refs/heads/*:refs/heads/*",
            "refs/tags/*:refs/tags/*",
        ],
    );
    let expected = heads_and_tags(&git, &src);
    assert_eq!(heads_and_tags(&git, &server.repo_path(&DEMO)), expected);

    // Clone: identical refs and objects.
    git.ok(
        work.path(),
        &[
            "-c",
            &proto,
            "clone",
            "--quiet",
            "--mirror",
            &url,
            "clone.git",
        ],
    );
    let clone = work.path().join("clone.git");
    assert_eq!(heads_and_tags(&git, &clone), expected);
    fsck_strict(&git, &clone);

    // Push a new commit from a second work tree, then fetch it into the first.
    git.ok(work.path(), &["-c", &proto, "clone", "--quiet", &url, "w2"]);
    let w2 = work.path().join("w2");
    std::fs::write(w2.join("new.txt"), "new\n").unwrap();
    git.ok(&w2, &["add", "new.txt"]);
    git.ok(&w2, &["commit", "-q", "-m", "New commit"]);
    git.ok(
        &w2,
        &[
            "-c",
            &proto,
            "push",
            "origin",
            "HEAD:refs/heads/main",
            "HEAD:refs/heads/new-branch",
        ],
    );
    let head = git.ok(&w2, &["rev-parse", "HEAD"]);

    git.ok(
        &src,
        &[
            "-c",
            &proto,
            "fetch",
            "--quiet",
            &url,
            "+refs/heads/*:refs/remotes/slath/*",
        ],
    );
    assert_eq!(
        git.ok(&src, &["rev-parse", "refs/remotes/slath/new-branch"]),
        head
    );

    // Deleting a branch works too.
    git.ok(
        &w2,
        &["-c", &proto, "push", "origin", ":refs/heads/new-branch"],
    );
    let refs = heads_and_tags(&git, &server.repo_path(&DEMO));
    assert!(!refs.contains("refs/heads/new-branch"));
    assert!(refs.contains(&format!("{} refs/heads/main", head.trim())));
    fsck_strict(&git, &server.repo_path(&DEMO));
}

#[test]
fn conf_git_01_clone_fetch_push_protocol_v0() {
    round_trip("0");
}

#[test]
fn conf_git_01_clone_fetch_push_protocol_v2() {
    round_trip("2");
}

#[test]
fn conf_git_01_v2_is_negotiated() {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let out = git
        .cmd(work.path())
        .env("GIT_TRACE_PACKET", "1")
        .args(["-c", "protocol.version=2", "ls-remote", &server.url(&DEMO)])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let trace = String::from_utf8_lossy(&out.stderr);
    assert!(
        trace.contains("< version 2"),
        "server did not speak v2:\n{trace}"
    );
}

#[test]
fn conf_git_01_fixtures_round_trip_unchanged() {
    // Binary files, symlinks, exec bits, Unicode and non-UTF-8 names, merges,
    // signatures, and submodules survive the trip byte for byte.
    for name in [
        "basic",
        "binary",
        "unicode",
        "merges",
        "signed",
        "submodule",
    ] {
        let server = TestServer::start();
        let git = GitClient::new();
        let work = tempfile::tempdir().unwrap();
        let src = work.path().join("src");
        fixtures::generate(name, &src, &[]);
        let url = server.url(&DEMO);
        git.ok(
            &src,
            &[
                "push",
                "--quiet",
                &url,
                "refs/heads/*:refs/heads/*",
                "refs/tags/*:refs/tags/*",
            ],
        );
        git.ok(
            work.path(),
            &["clone", "--quiet", "--mirror", &url, "clone.git"],
        );
        let clone = work.path().join("clone.git");
        assert_eq!(
            heads_and_tags(&git, &clone),
            heads_and_tags(&git, &src),
            "{name}"
        );
        fsck_strict(&git, &server.repo_path(&DEMO));
    }
}

#[test]
fn conf_git_01_reserved_refs_are_denied() {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    let url = server.url(&DEMO);
    for target in ["HEAD:refs/slath/x", "HEAD:refs/merge-requests/1/head"] {
        let err = git.fails(&src, &["push", &url, target]);
        assert!(err.contains("remote: slath:"), "no remote message: {err}");
        assert!(err.contains("reserved"), "{err}");
    }
    // The push is atomic: an allowed ref in the same push isn't written either.
    let err = git.fails(
        &src,
        &["push", &url, "HEAD:refs/heads/ok", "HEAD:refs/slath/y"],
    );
    assert!(err.contains("pre-receive hook declined"), "{err}");
    let refs = git.ok(
        &server.repo_path(&DEMO),
        &["for-each-ref", "--format=%(refname)"],
    );
    assert_eq!(refs, "", "rejected push left refs behind");
}

#[test]
fn conf_git_01_push_fails_closed_when_ipc_is_down() {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    let url = server.url(&DEMO);
    git.ok(&src, &["push", "--quiet", &url, "main"]);
    let before = heads_and_tags(&git, &server.repo_path(&DEMO));

    // Take the IPC listener away: the hook can't reach the server.
    std::fs::remove_file(server.ipc_socket()).unwrap();
    let err = git.fails(&src, &["push", &url, "feature"]);
    assert!(err.contains("push rejected"), "{err}");
    assert_eq!(heads_and_tags(&git, &server.repo_path(&DEMO)), before);
    // Fetching doesn't need the hooks and keeps working.
    git.ok(work.path(), &["clone", "--quiet", &url, "c"]);
}

#[test]
fn conf_git_01_gzip_request_bodies_are_accepted() {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    git.ok(&src, &["push", "--quiet", &server.url(&DEMO), "main"]);

    // A protocol v2 ls-refs request, gzip-compressed.
    let mut raw = Vec::new();
    raw.extend_from_slice(b"0014command=ls-refs\n");
    raw.extend_from_slice(b"0001");
    raw.extend_from_slice(b"0000");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).unwrap();
    let body = gz.finish().unwrap();
    let auth = base64_basic(&format!("git:{}", server.token));
    let mut req = format!(
        "POST /alice/demo.git/git-upload-pack HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {auth}\r\n\
         Content-Type: application/x-git-upload-pack-request\r\nContent-Encoding: gzip\r\n\
         Git-Protocol: version=2\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(&body);
    let resp = String::from_utf8_lossy(&server.raw_request(&req)).into_owned();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    assert!(resp.contains("refs/heads/main"), "{resp}");
}

#[test]
fn credentials_and_dumb_http() {
    let server = TestServer::start();
    let get = |path: &str, auth: Option<&str>| {
        let auth = auth
            .map(|a| format!("Authorization: Basic {}\r\n", base64_basic(a)))
            .unwrap_or_default();
        let req = format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}Connection: close\r\n\r\n");
        strip_date(&server.raw_request(req.as_bytes()))
    };
    let refs = "/info/refs?service=git-upload-pack";
    let token = format!("git:{}", server.token);
    // Missing or wrong credentials: byte-identical 401 for existing and
    // missing repositories.
    let existing = get(&format!("/alice/demo.git{refs}"), None);
    assert!(existing.starts_with("HTTP/1.1 401"), "{existing}");
    assert!(
        existing.contains("www-authenticate: Basic realm=\"Slath\""),
        "{existing}"
    );
    assert_eq!(existing, get(&format!("/alice/nope.git{refs}"), None));
    let unknown_token = format!("git:{}", slath_auth::token::new_pat().unwrap().expose());
    assert_eq!(
        existing,
        get(&format!("/alice/demo.git{refs}"), Some(&unknown_token))
    );
    assert_eq!(
        existing,
        get(&format!("/alice/nope.git{refs}"), Some(&unknown_token))
    );
    // An account password gets a hint to use a token instead, identical for
    // existing and missing repositories.
    let password = get(
        &format!("/alice/demo.git{refs}"),
        Some("alice:slath test password"),
    );
    assert!(password.starts_with("HTTP/1.1 401"), "{password}");
    assert!(
        password.contains("use a personal access token"),
        "{password}"
    );
    assert_eq!(
        password,
        get(
            &format!("/alice/nope.git{refs}"),
            Some("alice:slath test password")
        )
    );
    assert_eq!(
        existing,
        get(
            &format!("/alice/demo.git{refs}"),
            Some(&format!(":{}", server.token))
        )
    );
    // Authenticated: 404 for missing repos; both URL forms resolve.
    assert!(get(&format!("/alice/nope.git{refs}"), Some(&token)).starts_with("HTTP/1.1 404"));
    let ok = get(&format!("/alice/demo{refs}"), Some(&token));
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    assert!(ok.contains("content-type: application/x-git-upload-pack-advertisement"));
    assert!(ok.contains("cache-control: no-cache"));
    assert!(get(&format!("/ALICE/Demo.git{refs}"), Some(&token)).starts_with("HTTP/1.1 200"));
    // A token whose scopes don't include reading code is told so, not
    // that it can't push.
    let mut alice = server.login("alice", slath_tests::server::PASSWORD);
    let issues = slath_tests::http::create_token(&mut alice, "issues", &["issues:write"]);
    let refused = get(
        &format!("/alice/demo.git{refs}"),
        Some(&format!("git:{issues}")),
    );
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(
        refused.contains("this token can’t read repositories; it needs the repo:read scope"),
        "{refused}"
    );
    // Dumb HTTP isn't served.
    assert!(get("/alice/demo.git/info/refs", Some(&token)).starts_with("HTTP/1.1 404"));
    assert!(get("/alice/demo.git/HEAD", Some(&token)).starts_with("HTTP/1.1 404"));
    assert!(get("/alice/demo.git/objects/info/packs", Some(&token)).starts_with("HTTP/1.1 404"));
}

/// The response without the headers that differ on every request by design
/// (`Date`, `X-Request-Id`), so responses can be compared byte for byte.
fn strip_date(resp: &[u8]) -> String {
    String::from_utf8_lossy(resp)
        .lines()
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            !l.starts_with("date:") && !l.starts_with("x-request-id:")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn base64_basic(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for chunk in b.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Pushes `src`'s `main` as `slow` in eight pieces with half a second between
/// them, as over a slow line. Says whether the answer began before the last
/// piece, and returns the answer.
fn push_slowly(
    server: &TestServer,
    git: &GitClient,
    src: &Path,
    capabilities: &str,
) -> (bool, String) {
    let tip = git.ok(src, &["rev-parse", "main"]);
    let none = "0".repeat(40);
    let command = format!("{none} {} refs/heads/slow\0 {capabilities}\n", tip.trim());
    let mut body = format!("{:04x}{command}0000", command.len() + 4).into_bytes();
    let pack = git
        .cmd(src)
        .args(["pack-objects", "--all", "--stdout", "--quiet"])
        .output()
        .unwrap();
    body.extend(pack.stdout);

    let auth = base64_basic(&format!("git:{}", server.token));
    let mut stream = TcpStream::connect(server.addr).unwrap();
    write!(
        stream,
        "POST /alice/demo.git/git-receive-pack HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {auth}\r\n\
         Content-Type: application/x-git-receive-pack-request\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    let mut early = false;
    for (i, piece) in body.chunks(body.len().div_ceil(8)).enumerate() {
        if i > 0 {
            let pause = Duration::from_millis(500);
            stream.set_read_timeout(Some(pause)).unwrap();
            early |= stream.peek(&mut [0]).is_ok();
            if early {
                std::thread::sleep(pause);
            }
        }
        // Whoever has been answered already may not be listened to anymore.
        if stream.write_all(piece).is_err() {
            break;
        }
    }
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    (early, String::from_utf8_lossy(&answer).into_owned())
}

/// nginx stops passing a push on as soon as the answer to it begins, and then
/// both sides wait forever. So Slath answers when the push has arrived, also
/// if Git has something to say before, such as its progress.
#[test]
fn conf_git_01_a_push_is_answered_when_it_has_arrived() {
    let server = TestServer::start();
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    let (early, answer) = push_slowly(&server, &git, &src, "report-status side-band-64k");
    assert!(!early, "answered while the push was coming in: {answer}");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("ok refs/heads/slow"), "{answer}");
}

/// The limit for a silent connection doesn't end a push that's still coming
/// in, however long that takes.
#[test]
fn conf_git_01_a_push_can_take_longer_than_the_idle_timeout() {
    let server = TestServer::start_full(&[DEMO], "[limits]\ngit_transport_idle_timeout = \"2s\"\n");
    let git = GitClient::new();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fixtures::generate("basic", &src, &[]);
    let (_, answer) = push_slowly(&server, &git, &src, "report-status quiet");
    assert!(answer.contains("ok refs/heads/slow"), "{answer}");
    let landed = git.ok(&server.repo_path(&DEMO), &["rev-parse", "slow"]);
    assert_eq!(landed, git.ok(&src, &["rev-parse", "main"]));
}

/// More simultaneous pushes than the Git process limit allows all land,
/// and each merge request records its new revision: a push's hooks and a
/// revision's change identity both run Git commands while holding one Git
/// process already, which once made enough of them wait for each other.
#[test]
fn pushes_beyond_the_git_process_limit_all_land() {
    use serde_json::json;
    use slath_tests::server::PASSWORD;
    const N: usize = 8;
    let s = TestServer::start_full(&[DEMO], "[limits]\ngit_max_concurrent = 2\n");
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "t", &["repo:write", "mrs:write"]);
    let url = s.url(&DEMO);
    let git = GitClient::new();
    let w = tempfile::tempdir().unwrap();
    let wd = w.path();
    git.ok(wd, &["init", "-q", "-b", "main"]);
    std::fs::write(wd.join("README"), "demo\n").unwrap();
    git.ok(wd, &["add", "-A"]);
    git.ok(wd, &["commit", "-q", "-m", "init"]);
    git.ok(wd, &["push", "-q", "--force", &url, "main"]);
    let mut api = s.client();
    let mut numbers = Vec::new();
    for i in 0..N {
        let b = format!("topic-{i}");
        git.ok(wd, &["switch", "-q", "-c", &b, "main"]);
        std::fs::write(wd.join(format!("{b}.txt")), "one\n").unwrap();
        git.ok(wd, &["add", "-A"]);
        git.ok(wd, &["commit", "-q", "-m", &format!("Add {b}")]);
        git.ok(wd, &["push", "-q", &url, &b]);
        let r = api.api(
            "POST",
            "/api/v1/repos/alice/demo/merge-requests",
            Some(&token),
            Some(&json!({"source_branch": b, "title": format!("Change {i}")})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        numbers.push(r.json()["number"].as_i64().unwrap());
    }
    // Every branch gets a second commit, pushed by all clients at once.
    let pushes: Vec<_> = (0..N)
        .map(|i| {
            let url = url.clone();
            let src = wd.to_path_buf();
            std::thread::spawn(move || {
                let git = GitClient::new();
                let d = tempfile::tempdir().unwrap();
                let b = format!("topic-{i}");
                git.ok(
                    d.path(),
                    &["clone", "-q", "--branch", &b, src.to_str().unwrap(), "c"],
                );
                let c = d.path().join("c");
                std::fs::write(c.join(format!("{b}.txt")), "two\n").unwrap();
                git.ok(&c, &["commit", "-qam", &format!("Change {b} again")]);
                let out = git.cmd(&c).args(["push", "-q", &url, &b]).output().unwrap();
                (
                    out.status.success(),
                    String::from_utf8_lossy(&out.stderr).into_owned(),
                )
            })
        })
        .collect();
    for p in pushes {
        let (ok, err) = p.join().unwrap();
        assert!(ok, "{err}");
    }
    let start = std::time::Instant::now();
    for n in numbers {
        while api
            .api(
                "GET",
                &format!("/api/v1/repos/alice/demo/merge-requests/{n}"),
                Some(&token),
                None,
            )
            .json()["revisions"]
            != 2
        {
            assert!(
                start.elapsed().as_secs() < 60,
                "!{n} has no second revision\n{}",
                s.log()
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}
