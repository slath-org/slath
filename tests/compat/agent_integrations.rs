// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The reference agent integrations in `deploy/compose/agent-sandbox/agent/`:
//! the token cache that claims a work order and keeps its task token for
//! MCP clients and Git, and the scripted client that carries an order
//! through as an agent following the recipes would, from a Git and from a
//! jj checkout.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::work_orders::{World, bot, events, token};

fn agent_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../deploy/compose/agent-sandbox/agent")
}

/// alice/demo with a `main` branch, the `work_orders_only` bot `worker`
/// with the write role and a claim-only token, and on issue #1 a comment
/// by bob (a writer) and one by carol (a reader).
pub(crate) struct Setup {
    pub(crate) w: World,
    claim: String,
    /// Holds the claim token file and the token cache.
    pub(crate) dir: tempfile::TempDir,
}

impl Setup {
    fn start() -> Self {
        Self::start_with("")
    }

    /// With extra server configuration.
    pub(crate) fn start_with(config: &str) -> Self {
        let w = World::start_with(config);
        let claim = bot(&w.s, "alice", "worker", "work_orders:claim");
        let r = w.api(
            &w.alice,
            "PUT",
            "/collaborators/worker",
            Some(json!({"role": "write"})),
        );
        assert!(r.status < 300, "{}", r.body);
        let admin = token(&w.s, "alice", &["user:write"]);
        let r = w.s.client().api(
            "PATCH",
            "/api/v1/bots/worker",
            Some(&admin),
            Some(&json!({"work_orders_only": true})),
        );
        assert_eq!(r.status, 200, "{}", r.body);
        for (who, text) in [(&w.bob, "Keep the API stable."), (&w.carol, "Also do X.")] {
            let r = w.api(
                who,
                "POST",
                "/issues/1/comments",
                Some(json!({"body": text})),
            );
            assert_eq!(r.status, 201, "{}", r.body);
        }
        let git = slath_tests::server::GitClient::new();
        let src = tempfile::tempdir().unwrap();
        git.ok(src.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(src.path().join("README"), "demo\n").unwrap();
        git.ok(src.path(), &["add", "-A"]);
        git.ok(src.path(), &["commit", "-q", "-m", "init"]);
        git.ok(
            src.path(),
            &["push", "-q", &w.s.url(&slath_tests::server::DEMO), "main"],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("claim-token"), &claim).unwrap();
        std::fs::create_dir(dir.path().join("run")).unwrap();
        Self { w, claim, dir }
    }

    /// Delegates issue `issue` to `worker` as bob: the plan required and
    /// only writers' text readable.
    fn delegate(&self, issue: i64) -> i64 {
        let r = self.w.delegate(
            &self.w.bob,
            json!({"target": {"issue": issue}, "bot": "worker",
                   "plan": "required", "content_trust": "writers"}),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["number"].as_i64().unwrap()
    }

    /// A command running one of the scripts, configured for `order`.
    pub(crate) fn script(&self, name: &str, order: i64, renew_minutes: &str) -> Command {
        let mut c = Command::new("python3");
        let git = slath_tests::server::git_bin();
        let path = std::env::join_paths(git.parent().map(Path::to_path_buf).into_iter().chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        c.arg("-I")
            .arg(agent_dir().join(name))
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.path())
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("SLATH_URL", self.w.s.base())
            .env(
                "SLATH_CLAIM_TOKEN_FILE",
                self.dir.path().join("claim-token"),
            )
            .env("SLATH_WORK_ORDER", format!("alice/demo/{order}"))
            .env("SLATH_RENEW_MINUTES", renew_minutes);
        c
    }

    pub(crate) fn task_token(&self, order: i64, renew_minutes: &str) -> String {
        let out = self
            .script("slath-task-token", order, renew_minutes)
            .arg("token")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
}

pub(crate) fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// One MCP tool call with `token`: (HTTP status, JSON-RPC result).
fn mcp(s: &Setup, token: &str, name: &str, arguments: Value) -> (u16, Value) {
    let r = s.w.s.client().api_with(
        "POST",
        "/api/mcp",
        Some(token),
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": name, "arguments": arguments}})),
        &[
            ("accept", "application/json, text/event-stream"),
            ("mcp-protocol-version", "2025-11-25"),
        ],
    );
    let result = if r.status == 200 {
        r.json()["result"].clone()
    } else {
        Value::Null
    };
    (r.status, result)
}

fn push(s: &Setup, token: &str, branch: &str) -> Output {
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let url = crate::work_orders::url_with(&s.w, token);
    let alice = crate::work_orders::url_with(&s.w, &s.w.alice);
    git.ok(d.path(), &["clone", "-q", &alice, "c"]);
    let c = d.path().join("c");
    std::fs::write(c.join(branch.replace('/', "-")), "x\n").unwrap();
    git.ok(&c, &["add", "-A"]);
    git.ok(&c, &["commit", "-q", "-m", branch]);
    git.cmd(&c)
        .args(["push", &url, &format!("HEAD:refs/heads/{branch}")])
        .output()
        .unwrap()
}

#[test]
fn conf_agent_28_the_bots_own_token_does_nothing_beyond_claiming() {
    let s = Setup::start();
    let order = s.delegate(1);
    let demo = |extra: Value| {
        let mut a = json!({"ns": "alice", "repo": "demo"});
        if let (Value::Object(a), Value::Object(e)) = (&mut a, extra) {
            a.extend(e);
        }
        a
    };
    // It finds and reads its order, and claims it.
    let (status, r) = mcp(
        &s,
        &s.claim,
        "get_work_order",
        demo(json!({"number": order})),
    );
    assert_eq!(status, 200);
    assert_ne!(r["isError"], true, "{r}");
    let (_, r) = mcp(
        &s,
        &s.claim,
        "claim_work_order",
        demo(json!({"number": order})),
    );
    assert_ne!(r["isError"], true, "{r}");
    // Nothing else: no code, issue, or comment, and no write.
    for (tool, args) in [
        ("get_repo", json!({})),
        ("get_tree", json!({"ref": "main", "path": ""})),
        ("get_issue", json!({"number": 1})),
        ("list_issue_comments", json!({"number": 1})),
        (
            "submit_work_order_plan",
            json!({"number": order, "body": {"approach": "Anything."}}),
        ),
    ] {
        let (status, r) = mcp(&s, &s.claim, tool, demo(args));
        assert_eq!(status, 200, "{tool}");
        assert_eq!(r["isError"], true, "{tool}: {r}");
    }
    // Nor does it fetch or push, not even to the order's branches.
    let d = tempfile::tempdir().unwrap();
    let git = slath_tests::server::GitClient::new();
    let url = crate::work_orders::url_with(&s.w, &s.claim);
    let out = git
        .cmd(d.path())
        .args(["clone", "-q", &url, "c"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "the claim token cloned");
    let out = push(&s, &s.claim, &format!("wo/{order}/own"));
    assert!(!out.status.success(), "the claim token pushed");
    // A broader token of the same bot writes nothing either.
    let broad = bot(&s.w.s, "alice", "worker2", "repo:write,mrs:write");
    let r = s.w.api(
        &s.w.alice,
        "PUT",
        "/collaborators/worker2",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let admin = token(&s.w.s, "alice", &["user:write"]);
    let r = s.w.s.client().api(
        "PATCH",
        "/api/v1/bots/worker2",
        Some(&admin),
        Some(&json!({"work_orders_only": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!push(&s, &broad, "worker2/topic").status.success());
}

#[test]
fn conf_agent_28_renewal_revokes_the_earlier_token_and_work_goes_on() {
    let s = Setup::start();
    let order = s.delegate(1);
    let first = s.task_token(order, "5");
    assert!(first.starts_with("slath_tsk_"), "kept, not claimed again");
    assert_eq!(s.task_token(order, "5"), first, "the cache answers");
    let mode = std::fs::metadata(s.dir.path().join("run/slath"))
        .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
        .unwrap();
    assert_eq!(mode, 0o700);
    let file = std::fs::read_dir(s.dir.path().join("run/slath"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    let file_mode = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
            .unwrap()
    };
    assert_eq!(file_mode(&file), 0o600);
    // A directory that others can read is made private again.
    std::fs::set_permissions(
        s.dir.path().join("run/slath"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();

    // Less than the margin left: it claims again, and the first stops.
    let second = s.task_token(order, "61");
    assert_ne!(second, first);
    assert_eq!(file_mode(&s.dir.path().join("run/slath")), 0o700);
    assert_eq!(file_mode(&file), 0o600);
    let (status, _) = mcp(
        &s,
        &first,
        "get_work_order",
        json!({"ns": "alice", "repo": "demo", "number": order}),
    );
    assert_eq!(status, 401);

    // Someone claims behind the cache's back: the helpers notice the 401
    // and claim again, so the next call and the next push succeed.
    let r = s.w.api(
        &s.claim,
        "POST",
        &format!("/work-orders/{order}/claim"),
        None,
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let out = s
        .script("slath-task-token", order, "5")
        .arg("headers")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let headers: Value = serde_json::from_slice(&out.stdout).unwrap();
    let auth = headers["Authorization"].as_str().unwrap();
    let third = auth.strip_prefix("Bearer ").unwrap().to_owned();
    assert!(third != second && third.starts_with("slath_tsk_"), "{auth}");
    let (status, r) = mcp(
        &s,
        &third,
        "get_work_order",
        json!({"ns": "alice", "repo": "demo", "number": order}),
    );
    assert_eq!(status, 200);
    assert_ne!(r["isError"], true, "{r}");

    let r = s.w.api(
        &s.claim,
        "POST",
        &format!("/work-orders/{order}/claim"),
        None,
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let helper = format!(
        "credential.{}.helper=!python3 -I {} git-credential",
        s.w.s.base(),
        agent_dir().join("slath-task-token").display()
    );
    // As the recipe says: clear helpers for all hosts first.
    let reset = format!("credential.{}.helper=", s.w.s.base());
    let base = s.w.s.base();
    let url = format!("{base}/alice/demo.git");
    let run = |cwd: &Path, args: &[&str]| {
        let mut c = git.cmd(cwd);
        for (k, v) in [
            ("SLATH_URL", base.as_str()),
            ("SLATH_WORK_ORDER", &format!("alice/demo/{order}")),
        ] {
            c.env(k, v);
        }
        c.env("SLATH_CLAIM_TOKEN_FILE", s.dir.path().join("claim-token"))
            .env("XDG_RUNTIME_DIR", s.dir.path().join("run"))
            .args(["-c", &reset, "-c", &helper])
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(d.path(), &["clone", "-q", &url, "c"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let c = d.path().join("c");
    std::fs::write(c.join("renewed"), "x\n").unwrap();
    git.ok(&c, &["add", "-A"]);
    git.ok(&c, &["commit", "-q", "-m", "After renewal"]);
    // The plan is required: approve one so the push isn't refused for it.
    let r = s.w.api(
        &s.w.bob,
        "POST",
        &format!("/work-orders/{order}/plans"),
        Some(json!({"approach": "Add a file."})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = s.w.api(
        &s.w.bob,
        "POST",
        &format!("/work-orders/{order}/plans/1/approve"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let out = run(
        &c,
        &[
            "push",
            "-q",
            "origin",
            &format!("HEAD:refs/heads/wo/{order}/renewed"),
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!stderr(&out).contains("slath_"), "{}", stderr(&out));
    // A host the helper isn't for gets no answer from it.
    let out = s
        .script("slath-task-token", order, "5")
        .args(["git-credential", "get"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"protocol=https\nhost=example.org\n\n")?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn conf_agent_28_a_session_gets_one_token_lifetime() {
    let s = Setup::start();
    let order = s.delegate(1);
    let before = s.task_token(order, "5");
    // The session gets a fresh token; the earlier one is revoked.
    let out = s
        .script("slath-task-token", order, "5")
        .args(["exec", "--", "sh", "-c", "printf %s \"$SLATH_TASK_TOKEN\""])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let token = String::from_utf8(out.stdout).unwrap();
    assert!(
        token.starts_with("slath_tsk_") && token != before,
        "{token}"
    );
    assert_eq!(
        s.task_token(order, "5"),
        token,
        "the session's token is cached"
    );
    // The command gets nothing that leads to the claim token, with which
    // it could claim again and outlive its session.
    let out = s
        .script("slath-task-token", order, "5")
        .env("SLATH_CLAIM_TOKEN", &s.claim)
        .args([
            "exec",
            "--",
            "sh",
            "-c",
            "printf %s \"${SLATH_CLAIM_TOKEN-}${SLATH_CLAIM_TOKEN_FILE-}\"",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // Inside a session, the helpers answer with its token, even with the
    // cache out of reach (as in Codex's sandbox) and the margin passed.
    let inner = format!(
        "XDG_RUNTIME_DIR=/nonexistent SLATH_RENEW_MINUTES=61 python3 -I {} token",
        agent_dir().join("slath-task-token").display()
    );
    let out = s
        .script("slath-task-token", order, "5")
        .args(["exec", "--", "sh", "-c", &inner])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let inside = String::from_utf8(out.stdout).unwrap();
    assert!(
        inside.starts_with("slath_tsk_") && inside.trim() != token,
        "{inside}"
    );
    let claims = events(&s.w, i32::try_from(order).unwrap())
        .iter()
        .filter(|(a, _, _)| a == "work_order.claim")
        .count();
    assert_eq!(claims, 4, "only the sessions claimed");
    // It ends the session when less than the margin is left: here at once
    // (59.95 of 60 minutes), with the exit code of timeout(1).
    let start = Instant::now();
    let out = s
        .script("slath-task-token", order, "59.95")
        .args(["exec", "--", "sleep", "30"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(124), "{}", stderr(&out));
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(stderr(&out).contains("expires soon"), "{}", stderr(&out));

    // An ended order is a clear error, never the claim token.
    let r = s.w.api(
        &s.w.bob,
        "POST",
        &format!("/work-orders/{order}/stop"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let out = s
        .script("slath-task-token", order, "61")
        .arg("token")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("(ended)"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

/// The token cache with only `SLATH_URL` and the order set, and a claim
/// token that no instance knows.
fn cache_at(url: &str, dir: &Path) -> Output {
    Command::new("python3")
        .arg("-I")
        .arg(agent_dir().join("slath-task-token"))
        .arg("token")
        .env_clear()
        .env("XDG_RUNTIME_DIR", dir)
        .env("SLATH_URL", url)
        .env("SLATH_CLAIM_TOKEN", "slath_bot_notreal")
        .env("SLATH_WORK_ORDER", "alice/demo/1")
        .output()
        .unwrap()
}

#[test]
fn conf_agent_28_tokens_go_only_to_the_instance() {
    let dir = tempfile::tempdir().unwrap();
    // Plain HTTP only on this machine, and no credentials in the address.
    for url in ["http://example.org", "https://user:pw@example.org"] {
        let out = cache_at(url, dir.path());
        assert!(!out.status.success(), "{url}");
        assert!(out.stdout.is_empty());
        assert!(!stderr(&out).contains("pw"), "{}", stderr(&out));
    }
    let out = cache_at("http://localhost:9", dir.path());
    assert!(stderr(&out).contains("can't reach"), "{}", stderr(&out));

    // An instance that redirects: the claim fails, and the token never
    // reaches where the redirect points.
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let target = elsewhere.local_addr().unwrap();
    let instance = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = instance.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut c, _) = instance.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = c.read(&mut buf).unwrap();
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{target}/steal\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        c.write_all(reply.as_bytes()).unwrap();
    });
    let out = cache_at(&format!("http://{addr}"), dir.path());
    server.join().unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("gave 302"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
    assert!(elsewhere.accept().is_err(), "the redirect was followed");
}

impl Setup {
    /// Runs the scripted agent on `order` with `tool`, approves its plan
    /// as bob when it asks, and returns its steps by name.
    fn carry_through(&self, order: i64, tool: &str, jj: Option<&Path>) -> Vec<Value> {
        let work = tempfile::tempdir().unwrap();
        let mut c = self.script("scripted-agent", order, "5");
        c.args(["--tool", tool, "--plan-timeout", "60", "--workdir"])
            .arg(work.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(jj) = jj {
            c.arg("--jj").arg(jj);
        }
        let mut child = c.spawn().unwrap();
        let start = Instant::now();
        loop {
            if child.try_wait().unwrap().is_some() {
                let out = child.wait_with_output().unwrap();
                panic!(
                    "the agent ended before its plan: {}{}",
                    String::from_utf8_lossy(&out.stdout),
                    stderr(&out)
                );
            }
            // The plan itself is there a moment earlier than this event, and
            // an approval in between would come first in the history.
            let events = events(&self.w, i32::try_from(order).unwrap());
            let is_plan = |(action, decision, _): &(String, String, String)| {
                action.ends_with("/plans") && decision == "allowed"
            };
            if events.iter().any(is_plan) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no plan");
            std::thread::sleep(Duration::from_millis(200));
        }
        let r = self.w.api(
            &self.w.bob,
            "POST",
            &format!("/work-orders/{order}/plans/1/approve"),
            None,
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "{text}{}", stderr(&out));
        assert!(!text.contains("slath_"), "a token in the output: {text}");
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

pub(crate) fn find<'a>(steps: &'a [Value], name: &str) -> &'a Value {
    steps
        .iter()
        .find(|s| s["step"] == name)
        .unwrap_or_else(|| panic!("no step {name} in {steps:?}"))
}

/// What the order's merge request looks like afterwards: opened and pushed
/// by the bot, ready, with a brief, and every write of the run an
/// allowed event of the order.
fn check_done(s: &Setup, order: i64, steps: &[Value], tool: &str) {
    let w = &s.w;
    let read = find(steps, "read");
    assert_eq!(read["content_trust"], "writers", "{read}");
    assert_eq!(read["comments"], 2, "{read}");
    // carol is a reader: her comment reaches the task token withheld.
    assert_eq!(read["withheld"], 1, "{read}");
    assert_eq!(read["target_withheld"], false, "{read}");
    assert_eq!(find(steps, "planned")["version"], 1);
    find(steps, "plan_approved");
    assert_eq!(
        find(steps, "pushed")["branch"],
        format!("wo/{order}/{tool}")
    );
    let n = find(steps, "opened")["merge_request"].as_i64().unwrap();
    assert_eq!(find(steps, "ready")["draft"], false);

    let mr = w
        .api(&w.alice, "GET", &format!("/merge-requests/{n}"), None)
        .json();
    assert_eq!(mr["author"], "worker", "{mr}");
    assert_eq!(mr["draft"], false, "{mr}");
    assert_eq!(mr["accountable"]["work_order"], order, "{mr}");
    assert_eq!(mr["accountable"]["name"], "bob", "{mr}");
    let revs = w
        .api(
            &w.alice,
            "GET",
            &format!("/merge-requests/{n}/revisions"),
            None,
        )
        .json();
    assert_eq!(revs[0]["pushed_by"], "worker", "{revs}");
    let change = find(steps, "briefed")["change"]
        .as_str()
        .unwrap()
        .to_owned();
    let briefs = w
        .api(
            &w.alice,
            "GET",
            &format!("/merge-requests/{n}/changes/{change}/briefs"),
            None,
        )
        .json();
    assert_eq!(briefs["items"][0]["author"], "worker", "{briefs}");

    // The task token did all of it, claimed once: every write it tries is
    // an event of the order.
    let ev: Vec<String> = events(w, i32::try_from(order).unwrap())
        .into_iter()
        .map(|(a, d, _)| format!("{a} {d}"))
        .collect();
    assert_eq!(
        ev,
        [
            "work_order.create allowed",
            "work_order.claim allowed",
            "POST /work-orders/{number}/plans allowed",
            "work_order.plan_approve allowed",
            "git.push allowed",
            "POST /merge-requests allowed",
            "POST /merge-requests/{number}/changes/{change}/briefs allowed",
            "PATCH /merge-requests/{number} allowed",
        ]
    );
}

#[test]
fn conf_agent_28_the_scripted_client_completes_an_order_with_git() {
    let s = Setup::start();
    let order = s.delegate(1);
    let steps = s.carry_through(order, "git", None);
    let connected = find(&steps, "connected");
    assert_eq!(connected["protocol"], "2025-11-25", "{connected}");
    assert!(connected["tools"].as_u64().unwrap() > 40, "{connected}");
    check_done(&s, order, &steps, "git");
}

#[test]
fn conf_agent_28_the_scripted_client_completes_an_order_with_jj() {
    let s = Setup::start();
    for (version, bin) in crate::jj::jj_binaries() {
        let r = s.w.api(
            &s.w.alice,
            "POST",
            "/issues",
            Some(json!({"title": format!("Work for {version}")})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        let issue = r.json()["number"].as_i64().unwrap();
        for who in [&s.w.bob, &s.w.carol] {
            let r = s.w.api(
                who,
                "POST",
                &format!("/issues/{issue}/comments"),
                Some(json!({"body": "A note."})),
            );
            assert_eq!(r.status, 201, "{}", r.body);
        }
        let order = s.delegate(issue);
        let steps = s.carry_through(order, "jj", Some(&bin));
        check_done(&s, order, &steps, "jj");
    }
}
