// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Webhooks: deliveries are signed with a timestamp,
//! retried with a stable delivery ID, bounded, checked against the address
//! policy at every attempt, and only carry what the webhook's principal can
//! read; set to IDs only, they carry no text at all.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

const LOCAL: &str = "[webhooks]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";

/// A request the receiver got.
#[derive(Debug, Clone)]
pub(crate) struct Got {
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// A receiver on 127.0.0.1 that answers each request with the next status
/// of `statuses` (the last one repeats) and records what it got.
pub(crate) fn receiver(statuses: Vec<u16>) -> (u16, Arc<Mutex<Vec<Got>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&got);
    std::thread::spawn(move || {
        for (i, conn) in listener.incoming().enumerate() {
            let Ok(mut c) = conn else { continue };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut headers = Vec::new();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.trim_end().split_once(':') {
                    headers.push((k.trim().to_owned(), v.trim().to_owned()));
                }
            }
            let len: usize = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(0);
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            seen.lock().unwrap().push(Got { headers, body });
            let status = statuses[i.min(statuses.len() - 1)];
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            );
        }
    });
    (port, got)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut o, b| {
        let _ = write!(o, "{b:02x}");
        o
    })
}

/// The signature a receiver computes, independently of Slath's code.
fn expected_signature(secret: &str, timestamp: &str, body: &[u8]) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("sha256={}", hex(&mac.finalize().into_bytes()))
}

fn api(
    s: &TestServer,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> slath_tests::http::Resp {
    s.client().api(method, path, Some(token), body.as_ref())
}

fn wait_for(what: &str, s: &TestServer, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "{what}\n{}",
            s.log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn deliveries(s: &TestServer, token: &str, hook: &str) -> Vec<Value> {
    api(
        s,
        token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{hook}/deliveries"),
        None,
    )
    .json()
    .as_array()
    .unwrap()
    .clone()
}

#[test]
fn conf_api_02_deliveries_are_signed_and_carry_the_event() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    let (port, got) = receiver(vec![200]);
    let secret = "a shared secret of some length";
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(
            json!({"url": format!("http://127.0.0.1:{port}/hook?k=1"), "events": ["push"], "secret": secret}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let hook = r.json();
    assert!(
        hook.get("secret").is_none(),
        "a given secret isn't echoed: {hook}"
    );
    let id = hook["id"].as_str().unwrap().to_owned();

    // A push arrives signed over timestamp and body.
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README"), "hello\n").unwrap();
    git.ok(w, &["add", "."]);
    git.ok(w, &["commit", "-q", "-m", "First commit"]);
    git.ok(w, &["push", "-q", &s.url(&DEMO), "main"]);
    wait_for("no push delivery", &s, || !got.lock().unwrap().is_empty());
    let g = got.lock().unwrap()[0].clone();
    assert_eq!(g.header("X-Slath-Event"), "push");
    let ts = g.header("X-Slath-Timestamp").to_owned();
    let age = time::OffsetDateTime::now_utc().unix_timestamp() - ts.parse::<i64>().unwrap();
    assert!((0..60).contains(&age), "{ts}");
    assert_eq!(
        g.header("X-Slath-Signature-256"),
        expected_signature(secret, &ts, &g.body)
    );
    assert_ne!(
        g.header("X-Slath-Signature-256"),
        expected_signature("another secret entirely", &ts, &g.body)
    );
    let p = g.json();
    assert_eq!(p["event"], "push");
    assert_eq!(p["action"], "created");
    assert_eq!(p["repository"]["full_name"], "alice/demo");
    assert_eq!(p["sender"]["username"], "alice");
    assert_eq!(p["push"]["ref"], "refs/heads/main");
    assert_eq!(p["push"]["commits"][0]["message"], "First commit");
    // The delivery log has it.
    wait_for("not delivered", &s, || {
        deliveries(&s, &token, &id)
            .first()
            .is_some_and(|d| d["state"] == "delivered")
    });
    let did = deliveries(&s, &token, &id)[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(g.header("X-Slath-Delivery"), did);
    let detail = api(
        &s,
        &token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}"),
        None,
    )
    .json();
    assert_eq!(detail["attempts"][0]["status"], 200, "{detail}");
    assert_eq!(detail["attempts"][0]["response"], "ok", "{detail}");
    // Redelivery sends the same payload with a new ID.
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}/redeliver"),
        None,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    wait_for("no redelivery", &s, || got.lock().unwrap().len() == 2);
    let again = got.lock().unwrap()[1].clone();
    assert_ne!(again.header("X-Slath-Delivery"), did);
    assert_eq!(again.json(), p);
    // A generated secret is shown once.
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{port}/b"), "events": ["issue"]})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let generated = r.json()["secret"].as_str().unwrap().to_owned();
    assert!(generated.len() >= 16);
    let listed = api(&s, &token, "GET", "/api/v1/repos/alice/demo/webhooks", None).body;
    assert!(
        !listed.contains(&generated) && !listed.contains(secret),
        "{listed}"
    );
    assert_eq!(
        s.db.query_one("SELECT count(*)::text FROM audit_events WHERE action = 'webhook.create'"),
        "2"
    );
}

#[test]
fn conf_api_02_retries_keep_the_delivery_id_and_failures_switch_it_off() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    // A redirect is a failure, not followed; then an error; then success.
    let (port, got) = receiver(vec![302, 500, 204]);
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(
            json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["push"], "secret": "0123456789abcdef"}),
        ),
    );
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    let did = r.json()["delivery_id"].as_str().unwrap().to_owned();
    let due_now = || {
        s.db.execute(&format!(
            "UPDATE jobs SET run_at = now() WHERE kind = 'webhook.deliver' AND payload->>'delivery_id' = '{did}' AND state = 'ready'"
        ));
    };
    for n in 1..=3 {
        wait_for("no attempt", &s, || got.lock().unwrap().len() == n);
        if n < 3 {
            // The next attempt waits (1, then 2 minutes); don't.
            wait_for("no retry queued", &s, || {
                s.db.query_one(&format!(
                    "SELECT count(*)::text FROM jobs WHERE kind = 'webhook.deliver' AND payload->>'delivery_id' = '{did}' AND state = 'ready' AND run_at > now() + interval '30 seconds'"
                )) == "1"
            });
            due_now();
        }
    }
    let ids: Vec<String> = got
        .lock()
        .unwrap()
        .iter()
        .map(|g| g.header("X-Slath-Delivery").to_owned())
        .collect();
    assert_eq!(ids, vec![did.clone(); 3]);
    wait_for("not delivered", &s, || {
        api(
            &s,
            &token,
            "GET",
            &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}"),
            None,
        )
        .json()["state"]
            == "delivered"
    });
    let detail = api(
        &s,
        &token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}"),
        None,
    )
    .json();
    let errors: Vec<&Value> = detail["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["error"])
        .collect();
    assert_eq!(errors[0], "redirects aren’t followed", "{detail}");
    assert_eq!(errors[1], "the receiver answered 500", "{detail}");
    assert!(errors[2].is_null());
    let hook = api(
        &s,
        &token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}"),
        None,
    )
    .json();
    assert_eq!(hook["consecutive_failures"], 0, "success resets the count");

    // After 50 failed attempts in a row, the webhook is switched off.
    let (bad, _) = receiver(vec![500]);
    s.db.execute(&format!(
        "UPDATE webhooks SET url = 'http://127.0.0.1:{bad}/', consecutive_failures = 49 WHERE id = '{id}'"
    ));
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    assert_eq!(r.status, 202);
    wait_for("not switched off", &s, || {
        api(
            &s,
            &token,
            "GET",
            &format!("/api/v1/repos/alice/demo/webhooks/{id}"),
            None,
        )
        .json()["active"]
            == false
    });
    let hook = api(
        &s,
        &token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}"),
        None,
    )
    .json();
    assert_eq!(
        hook["disabled_reason"], "50 failed deliveries in a row",
        "{hook}"
    );
    assert_eq!(
        s.db.query_one("SELECT count(*)::text FROM audit_events WHERE action = 'webhook.disabled'"),
        "1"
    );
}

#[test]
fn conf_api_02_internal_destinations_are_refused_at_every_attempt() {
    // Without an allowed network, loopback and private addresses are
    // refused when the webhook is saved.
    let strict = TestServer::start_full(&[DEMO], "[webhooks]\nallow_http = true\n");
    let mut alice = strict.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    for url in [
        "http://127.0.0.1:9/",
        "http://localhost:9/",
        "http://[::1]:9/",
        "http://10.1.2.3/",
        "http://169.254.169.254/latest/meta-data",
        "http://[::ffff:127.0.0.1]/",
        "ftp://example.org/",
    ] {
        let r = api(
            &strict,
            &token,
            "POST",
            "/api/v1/repos/alice/demo/webhooks",
            Some(json!({"url": url, "events": ["push"]})),
        );
        assert_eq!(r.status, 422, "{url}: {}", r.body);
    }
    drop(strict);

    // A destination that becomes internal after it was saved (as with DNS
    // rebinding) is checked again at the attempt, and nothing connects.
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    let (port, got) = receiver(vec![200]);
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["push"]})),
    );
    let id = r.json()["id"].as_str().unwrap().to_owned();
    s.db.execute(&format!(
        "UPDATE webhooks SET url = 'http://10.0.0.1:{port}/' WHERE id = '{id}'"
    ));
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    let did = r.json()["delivery_id"].as_str().unwrap().to_owned();
    wait_for("no attempt", &s, || {
        api(
            &s,
            &token,
            "GET",
            &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}"),
            None,
        )
        .json()["attempts"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    });
    let detail = api(
        &s,
        &token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{did}"),
        None,
    )
    .json();
    assert!(
        detail["attempts"][0]["error"]
            .as_str()
            .unwrap()
            .contains("internal or reserved network"),
        "{detail}"
    );
    assert!(got.lock().unwrap().is_empty());
}

#[test]
fn conf_api_02_events_reach_only_principals_who_can_read_them() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    s.create_user("bob", PASSWORD, false);
    let mut alice = s.login("alice", PASSWORD);
    let alice_token = slath_tests::http::create_token(&mut alice, "a", &["repo:write"]);
    let r = api(
        &s,
        &alice_token,
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/bob",
        Some(json!({"role": "admin"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let mut bob = s.login("bob", PASSWORD);
    let bob_token = slath_tests::http::create_token(&mut bob, "b", &["repo:write", "issues:write"]);
    let (port, got) = receiver(vec![200]);
    let r = api(
        &s,
        &bob_token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["issue"]})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    // Bob's webhook hears about a new issue while he can read the repository.
    let mut issues = s.login("alice", PASSWORD);
    let issues_token = slath_tests::http::create_token(&mut issues, "i", &["issues:write"]);
    let r = api(
        &s,
        &issues_token,
        "POST",
        "/api/v1/repos/alice/demo/issues",
        Some(json!({"title": "First"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    wait_for("no issue delivery", &s, || got.lock().unwrap().len() == 1);
    let p = got.lock().unwrap()[0].json();
    assert_eq!(
        (p["event"].as_str(), p["action"].as_str()),
        (Some("issue"), Some("opened"))
    );
    assert_eq!(p["issue"]["title"], "First");
    // Once Bob can't read it any more, nothing is queued for his webhook.
    let r = api(
        &s,
        &alice_token,
        "DELETE",
        "/api/v1/repos/alice/demo/collaborators/bob",
        None,
    );
    assert!(r.status < 300, "{}", r.body);
    let r = api(
        &s,
        &issues_token,
        "POST",
        "/api/v1/repos/alice/demo/issues",
        Some(json!({"title": "Second"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(got.lock().unwrap().len(), 1);
    assert_eq!(
        s.db.query_one(&format!(
            "SELECT count(*)::text FROM webhook_deliveries WHERE webhook_id = '{id}'"
        )),
        "1"
    );
    // And Bob can't see or change it there now.
    let r = api(
        &s,
        &bob_token,
        "GET",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}"),
        None,
    );
    assert_eq!(r.status, 404, "{}", r.body);
}

/// The code block after `marker` in the user guide.
fn sample(marker: &str) -> String {
    let doc = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/user/webhooks.md"
    ))
    .unwrap();
    let start = doc
        .find(&format!("{marker}\n"))
        .unwrap_or_else(|| panic!("no {marker} block"));
    let rest = &doc[start + marker.len()..];
    let code = &rest[rest.find('\n').unwrap() + 1..];
    code[..code.find("\n```").unwrap()].to_owned()
}

/// Runs a documented verification sample on a request: genuine, tampered.
fn check_sample(
    program: &str,
    ext: &str,
    code: &str,
    secret: &str,
    g: &Got,
) -> Option<(String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let body = dir.path().join("body");
    std::fs::write(&body, &g.body).unwrap();
    let tampered = dir.path().join("tampered");
    let mut t = g.body.clone();
    t.push(b' ');
    std::fs::write(&tampered, &t).unwrap();
    let script = dir.path().join(format!("verify.{ext}"));
    let harness = if ext == "py" {
        "\nimport sys\nprint(verify(sys.argv[1].encode(), sys.argv[2], sys.argv[3], open(sys.argv[4], 'rb').read()))\n"
    } else {
        "\nconst fs = require('node:fs');\nconst a = process.argv.slice(2);\nconsole.log(verify(a[0], a[1], a[2], fs.readFileSync(a[3])) ? 'True' : 'False');\n"
    };
    std::fs::write(&script, format!("{code}{harness}")).unwrap();
    let run = |file: &std::path::Path| {
        let mut cmd = std::process::Command::new(program);
        if ext == "py" {
            cmd.arg("-I");
        }
        let out = cmd
            .arg(&script)
            .args([
                secret,
                g.header("X-Slath-Timestamp"),
                g.header("X-Slath-Signature-256"),
            ])
            .arg(file)
            .output()
            .ok()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    Some((run(&body)?, run(&tampered)?))
}

#[test]
fn conf_api_02_the_documented_signature_checks_pass() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    let (port, got) = receiver(vec![200]);
    let secret = "the receiver's own secret";
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(
            json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["push"], "secret": secret}),
        ),
    );
    let id = r.json()["id"].as_str().unwrap().to_owned();
    api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    wait_for("no ping", &s, || !got.lock().unwrap().is_empty());
    let g = got.lock().unwrap()[0].clone();
    assert_eq!(g.json()["event"], "ping");
    let python = check_sample("python3", "py", &sample("```python"), secret, &g)
        .expect("python3 is needed to check the documented sample");
    assert_eq!(python, ("True".into(), "False".into()));
    // Node.js is optional on test machines.
    if let Some(js) = check_sample("node", "js", &sample("```js"), secret, &g) {
        assert_eq!(js, ("True".into(), "False".into()));
    }
}

/// The settings pages: adding without a secret shows the generated one
/// once, the delivery log and a delivery's page work, and only
/// administrators (owners for organizations) see any of it.
#[test]
fn webhook_pages_for_administrators_and_owners_only() {
    use slath_tests::http::submit;
    let s = TestServer::start_full(&[DEMO], LOCAL);
    s.create_user("bob", PASSWORD, false);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "t", &["repo:write", "user:write"]);
    let r = api(
        &s,
        &token,
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/bob",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let (port, got) = receiver(vec![200]);
    let base = "/alice/demo/settings/webhooks";
    let url = format!("http://127.0.0.1:{port}/ui");
    let r = submit(
        &mut alice,
        base,
        base,
        &[
            ("url", url.as_str()),
            ("events", "push"),
            ("events", "issue"),
            ("active", "1"),
        ],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("be shown again"), "{}", r.body);
    let secret = r
        .body
        .split("id=\"new-secret\"")
        .nth(1)
        .and_then(|t| t.split("value=\"").nth(1))
        .and_then(|t| t.split('"').next())
        .unwrap()
        .to_owned();
    assert!(secret.len() >= 16);
    let list = alice.get(base).body;
    assert!(
        list.contains(&url) && list.contains("push, issue"),
        "{list}"
    );
    assert!(!list.contains(&secret));
    let hook = s.db.query_one("SELECT id::text FROM webhooks");
    let page = format!("{base}/{hook}");
    assert!(!alice.get(&page).body.contains(&secret), "shown once only");
    // A ping shows in the log and has its own page.
    let r = submit(&mut alice, &page, &format!("{page}/ping"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    wait_for("no ping", &s, || !got.lock().unwrap().is_empty());
    let g = got.lock().unwrap()[0].clone();
    assert_eq!(
        g.header("X-Slath-Signature-256"),
        expected_signature(&secret, g.header("X-Slath-Timestamp"), &g.body)
    );
    let delivery = g.header("X-Slath-Delivery").to_owned();
    wait_for("not delivered", &s, || {
        alice.get(&page).body.contains("Delivered")
    });
    let d = alice.get(&format!("{page}/deliveries/{delivery}"));
    assert_eq!(d.status, 200);
    assert!(
        d.body.contains("Answered 200.") && d.body.contains("Small changes, reviewed well."),
        "{}",
        d.body
    );
    // Changing the events keeps the secret unless a new one is given.
    let r = submit(
        &mut alice,
        &page,
        &page,
        &[("url", url.as_str()), ("events", "status"), ("active", "1")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(alice.get(base).body.contains(">status<"));
    // Writers who aren't administrators, and strangers, see nothing.
    let mut bob = s.login("bob", PASSWORD);
    for path in [
        base.to_owned(),
        page.clone(),
        format!("{page}/deliveries/{delivery}"),
    ] {
        assert_eq!(bob.get(&path).status, 404, "{path}");
    }
    let r = submit(
        &mut bob,
        "/-/settings/profile",
        &format!("{page}/delete"),
        &[],
    );
    assert_eq!(r.status, 404, "{}", r.body);
    // Organizations: owners only.
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/orgs",
        Some(json!({"name": "acme"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(alice.get("/acme/-/webhooks").status, 200);
    assert_eq!(bob.get("/acme/-/webhooks").status, 404);
    // Deleting removes it.
    let r = submit(&mut alice, &page, &format!("{page}/delete"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(alice.get(base).body.contains("No webhooks yet."));
}

/// Webhook secrets and tokens never come back (catalogue C24): not from
/// the API's hook, list, and delivery answers, not from the settings
/// pages, not in error answers, and no response carries internal
/// `X-Slath-*` headers. Deliveries carry the signature, never the secret.
#[test]
fn conf_sec_04_no_secrets_in_responses() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    let (port, got) = receiver(vec![200]);
    let secret = "a webhook secret nobody may read back";
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(
            json!({"url": format!("http://127.0.0.1:{port}/hook"), "events": ["push"], "secret": secret}),
        ),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    assert!(r.status < 300, "{}", r.body);
    wait_for("no ping", &s, || !got.lock().unwrap().is_empty());
    wait_for("ping not logged", &s, || {
        !deliveries(&s, &token, &id).is_empty()
    });
    let did = deliveries(&s, &token, &id)[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let hook = format!("/api/v1/repos/alice/demo/webhooks/{id}");
    let mut answers = Vec::new();
    for path in [
        hook.clone(),
        "/api/v1/repos/alice/demo/webhooks".to_owned(),
        format!("{hook}/deliveries"),
        format!("{hook}/deliveries/{did}"),
    ] {
        let r = api(&s, &token, "GET", &path, None);
        assert_eq!(r.status, 200, "{path}");
        answers.push((path, r));
    }
    for path in [
        "/alice/demo/settings/webhooks".to_owned(),
        format!("/alice/demo/settings/webhooks/{id}"),
        format!("/alice/demo/settings/webhooks/{id}/deliveries/{did}"),
    ] {
        let r = alice.get(&path);
        assert_eq!(r.status, 200, "{path}");
        answers.push((path, r));
    }
    // Error answers.
    for (method, body) in [
        (
            "POST",
            json!({"url": "ftp://x", "events": ["push"], "secret": secret}),
        ),
        ("PATCH", json!({"url": "not a url", "secret": secret})),
    ] {
        let path = if method == "POST" {
            "/api/v1/repos/alice/demo/webhooks".to_owned()
        } else {
            hook.clone()
        };
        let r = api(&s, &token, method, &path, Some(body));
        assert_eq!(r.status, 422, "{method} {path}: {}", r.body);
        answers.push((format!("{method} {path}"), r));
    }
    for (what, r) in &answers {
        assert!(!r.body.contains(secret), "{what} shows the secret");
        assert!(!r.body.contains(&token), "{what} shows the token");
        assert!(
            !r.headers
                .iter()
                .any(|(k, _)| k.to_ascii_lowercase().starts_with("x-slath")),
            "{what}: internal header in {:?}",
            r.headers
        );
    }
    let g = got.lock().unwrap()[0].clone();
    assert!(!String::from_utf8_lossy(&g.body).contains(secret));
    assert!(!g.headers.iter().any(|(_, v)| v.contains(secret)));
}

/// A webhook target that redirects isn't followed (catalogue C16): a 302
/// to another address gets no request there, and the delivery fails.
#[test]
fn conf_sec_04_ssrf_webhook_redirects_not_followed() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "hooks", &["repo:write"]);
    // The internal service a redirect points at: counts connections.
    let inner = TcpListener::bind("127.0.0.1:0").unwrap();
    let inner_port = inner.local_addr().unwrap().port();
    let hits = Arc::new(Mutex::new(0));
    let h = Arc::clone(&hits);
    std::thread::spawn(move || {
        for conn in inner.incoming() {
            if conn.is_ok() {
                *h.lock().unwrap() += 1;
            }
        }
    });
    let outer = TcpListener::bind("127.0.0.1:0").unwrap();
    let outer_port = outer.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in outer.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                line.clear();
            }
            let _ = write!(
                c,
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{inner_port}/internal\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{outer_port}/hook"), "events": ["push"]})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{id}/ping"),
        None,
    );
    assert!(r.status < 300, "{}", r.body);
    let attempts = || {
        let Some(d) = deliveries(&s, &token, &id).first().cloned() else {
            return (Value::Null, Vec::new());
        };
        let detail = api(
            &s,
            &token,
            "GET",
            &format!(
                "/api/v1/repos/alice/demo/webhooks/{id}/deliveries/{}",
                d["id"].as_str().unwrap()
            ),
            None,
        )
        .json();
        (
            d,
            detail["attempts"].as_array().cloned().unwrap_or_default(),
        )
    };
    wait_for("no attempt", &s, || !attempts().1.is_empty());
    let (d, tries) = attempts();
    assert_ne!(d["state"], "delivered", "{d}");
    assert_eq!(tries[0]["status"], 302, "{tries:?}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(*hits.lock().unwrap(), 0, "the redirect was followed");
}

/// Placed in every text field of the fixture.
const MARK: &str = "zqmarkerqz";

/// Every `api_url` in `v`, at any depth.
fn api_urls(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    ("api_url", Value::String(u)) => out.push(u.clone()),
                    _ => api_urls(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| api_urls(x, out)),
        _ => {}
    }
}

#[test]
fn conf_api_07_ids_only_deliveries_carry_no_text_for_any_event() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    s.create_user("eve", PASSWORD, false);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(
        &mut alice,
        "all",
        &[
            "repo:write",
            "issues:write",
            "mrs:write",
            "statuses:write",
            "user:write",
        ],
    );
    let (port, got) = receiver(vec![200]);
    let secret = "a shared secret of some length";
    let events = [
        "push",
        "merge_request",
        "merge_request_comment",
        "merge_request_review",
        "fork",
        "issue",
        "issue_comment",
        "status",
        "repo",
        "work_order",
    ];
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({
            "url": format!("http://127.0.0.1:{port}/"), "events": events,
            "secret": secret, "payload": "ids",
        })),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["payload"], "ids");
    let hook = r.json()["id"].as_str().unwrap().to_owned();
    // A control with full payloads shows the fixture's text reaches them.
    let (full_port, full) = receiver(vec![200]);
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{full_port}/"), "events": events})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(
            json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["push"], "payload": "most"}),
        ),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("payload"), "{}", r.body);

    // Text with the marker everywhere a user can put it.
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let who = format!("Author {MARK}");
    let mail = format!("{MARK}@example.org");
    let (name, email) = (format!("user.name={who}"), format!("user.email={mail}"));
    let as_marked = |args: &[&str]| {
        let mut v: Vec<&str> = vec!["-c", &name, "-c", &email];
        v.extend_from_slice(args);
        git.ok(w, &v);
    };
    git.ok(w, &["init", "-q", "-b", "main"]);
    std::fs::write(w.join("README"), "hello\n").unwrap();
    as_marked(&["add", "."]);
    as_marked(&[
        "commit",
        "-q",
        "-m",
        &format!("First {MARK}\n\nbody {MARK}"),
    ]);
    as_marked(&["push", "-q", &s.url(&DEMO), "main"]);
    as_marked(&["switch", "-q", "-c", "topic"]);
    std::fs::write(w.join("notes"), "notes\n").unwrap();
    as_marked(&["add", "."]);
    as_marked(&["commit", "-q", "-m", &format!("Notes {MARK}")]);
    as_marked(&["push", "-q", &s.url(&DEMO), "topic"]);
    let head = git.ok(w, &["rev-parse", "HEAD"]).trim().to_owned();
    let post = |path: &str, body: Value| {
        let r = api(
            &s,
            &token,
            "POST",
            &format!("/api/v1/repos/alice/demo{path}"),
            Some(body),
        );
        assert!(r.status < 300, "{path}: {}", r.body);
        r.json()
    };
    post(
        "/issues",
        json!({"title": format!("Issue {MARK}"), "body": format!("Body {MARK}")}),
    );
    post(
        "/issues/1/comments",
        json!({"body": format!("Comment {MARK}")}),
    );
    let mr = post(
        "/merge-requests",
        json!({"source_branch": "topic", "title": format!("MR {MARK}"), "description": format!("Desc {MARK}")}),
    );
    let n = mr["number"].as_i64().unwrap();
    wait_for("no revision", &s, || {
        api(
            &s,
            &token,
            "GET",
            &format!("/api/v1/repos/alice/demo/merge-requests/{n}"),
            None,
        )
        .json()["revisions"]
            == 1
    });
    post(
        &format!("/merge-requests/{n}/comments"),
        json!({"body": format!("MR comment {MARK}")}),
    );
    post(
        &format!("/merge-requests/{n}/threads"),
        json!({"body": format!("Thread {MARK}")}),
    );
    post(
        &format!("/merge-requests/{n}/reviews"),
        json!({"verdict": "comment", "body": format!("Review {MARK}")}),
    );
    post(
        &format!("/statuses/{head}"),
        json!({
            "state": "failure", "context": "ci/build",
            "description": format!("Failed {MARK}"),
            "target_url": format!("https://ci.example.org/{MARK}"),
            "annotations": [{"path": "notes", "line_start": 1, "severity": "warning", "message": format!("Finding {MARK}")}],
        }),
    );
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/forks",
        Some(json!({"namespace": "alice", "name": "demo-fork"})),
    );
    assert_eq!(r.status, 202, "{}", r.body);

    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/user/bots",
        Some(json!({"username": "helper", "display_name": "Helper"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = api(
        &s,
        &token,
        "PUT",
        "/api/v1/repos/alice/demo/collaborators/helper",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    post(
        "/work-orders",
        json!({"target": {"issue": 1}, "bot": "helper", "goal": format!("Goal {MARK}")}),
    );

    // Every event arrived, signed, with no marker in it.
    let want = [
        "push",
        "issue",
        "issue_comment",
        "merge_request",
        "merge_request_comment",
        "merge_request_review",
        "status",
        "work_order",
        "fork",
    ];
    wait_for("not every event arrived", &s, || {
        let g = got.lock().unwrap();
        want.iter()
            .all(|e| g.iter().any(|x| x.header("X-Slath-Event") == *e))
            && g.iter()
                .filter(|x| x.header("X-Slath-Event") == "merge_request_comment")
                .count()
                == 2
    });
    let mut urls = Vec::new();
    for g in got.lock().unwrap().iter() {
        let text = String::from_utf8_lossy(&g.body);
        assert!(
            !text.contains(MARK),
            "{}: {text}",
            g.header("X-Slath-Event")
        );
        assert_eq!(
            g.header("X-Slath-Signature-256"),
            expected_signature(secret, g.header("X-Slath-Timestamp"), &g.body)
        );
        assert!(!g.header("X-Slath-Delivery").is_empty());
        let p = g.json();
        assert_eq!(p["event"], g.header("X-Slath-Event"), "{p}");
        api_urls(&p, &mut urls);
        // Each object says where to read it.
        for key in [
            "push",
            "issue",
            "merge_request",
            "comment",
            "review",
            "status",
            "work_order",
            "fork",
        ] {
            if let Some(o) = p.get(key) {
                assert!(o["api_url"].is_string(), "{key} without api_url: {p}");
            }
        }
    }
    wait_for("not every full delivery arrived", &s, || {
        full.lock().unwrap().len() >= got.lock().unwrap().len()
    });
    for e in &want[..8] {
        let f = full.lock().unwrap();
        let marked = f
            .iter()
            .filter(|x| x.header("X-Slath-Event") == *e)
            .all(|x| String::from_utf8_lossy(&x.body).contains(MARK));
        assert!(marked, "the full {e} payload has no marker");
    }
    let p = got
        .lock()
        .unwrap()
        .iter()
        .find(|g| g.header("X-Slath-Event") == "merge_request")
        .unwrap()
        .json();
    assert_eq!(p["merge_request"]["number"], n, "{p}");
    assert_eq!(p["merge_request"]["source_branch"], "topic", "{p}");
    assert!(p["merge_request"].get("title").is_none(), "{p}");

    // The stored deliveries have no text either.
    for dl in deliveries(&s, &token, &hook) {
        let did = dl["id"].as_str().unwrap();
        let body = api(
            &s,
            &token,
            "GET",
            &format!("/api/v1/repos/alice/demo/webhooks/{hook}/deliveries/{did}"),
            None,
        )
        .body;
        assert!(!body.contains(MARK), "{body}");
    }

    // The URLs answer the receiver's own token, and nobody else.
    let mut eve = s.login("eve", PASSWORD);
    let outsider = slath_tests::http::create_token(&mut eve, "e", &["repo:read"]);
    let mut reader = s.login("alice", PASSWORD);
    let receiver_token = slath_tests::http::create_token(&mut reader, "r", &["repo:read"]);
    urls.sort();
    urls.dedup();
    assert!(urls.len() >= 8, "{urls:?}");
    let mut client = s.client();
    for u in &urls {
        let path = u
            .strip_prefix(s.base().trim_end_matches('/'))
            .unwrap_or_else(|| panic!("{u}"));
        let r = client.api("GET", path, Some(&receiver_token), None);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let r = client.api("GET", path, Some(&outsider), None);
        assert_eq!(r.status, 404, "{path} for an outsider: {}", r.body);
        let r = client.api("GET", path, None, None);
        assert_eq!(r.status, 404, "{path} anonymously: {}", r.body);
    }

    // The repository event last, as it changes who can read the URLs; and
    // a ping.
    let r = api(
        &s,
        &token,
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(json!({"visibility": "internal"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{hook}/ping"),
        None,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    wait_for("no repo event or ping", &s, || {
        let g = got.lock().unwrap();
        ["repo", "ping"]
            .iter()
            .all(|e| g.iter().any(|x| x.header("X-Slath-Event") == *e))
    });
    let g = got.lock().unwrap();
    let repo = g
        .iter()
        .find(|x| x.header("X-Slath-Event") == "repo")
        .unwrap()
        .json();
    assert_eq!(repo["change"]["visibility"]["to"], "internal", "{repo}");
    let ping = g
        .iter()
        .find(|x| x.header("X-Slath-Event") == "ping")
        .unwrap()
        .json();
    assert_eq!(ping["webhook"]["id"], hook.as_str(), "{ping}");
}

#[test]
fn conf_api_07_a_switch_to_ids_only_also_thins_redeliveries() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    let mut alice = s.login("alice", PASSWORD);
    let token = slath_tests::http::create_token(&mut alice, "t", &["repo:write", "issues:write"]);
    let (port, got) = receiver(vec![200]);
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/webhooks",
        Some(json!({"url": format!("http://127.0.0.1:{port}/"), "events": ["issue"]})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["payload"], "full", "full by default");
    let hook = r.json()["id"].as_str().unwrap().to_owned();
    let r = api(
        &s,
        &token,
        "POST",
        "/api/v1/repos/alice/demo/issues",
        Some(json!({"title": format!("Issue {MARK}")})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    wait_for("no delivery", &s, || got.lock().unwrap().len() == 1);
    assert!(String::from_utf8_lossy(&got.lock().unwrap()[0].body).contains(MARK));

    // Switched: a redelivery of the full one goes out without text, and
    // the other fields stay as they were.
    let r = api(
        &s,
        &token,
        "PATCH",
        &format!("/api/v1/repos/alice/demo/webhooks/{hook}"),
        Some(json!({"payload": "ids"})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (r.json()["payload"].as_str(), r.json()["events"][0].as_str()),
        (Some("ids"), Some("issue"))
    );
    let did = deliveries(&s, &token, &hook)[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = api(
        &s,
        &token,
        "POST",
        &format!("/api/v1/repos/alice/demo/webhooks/{hook}/deliveries/{did}/redeliver"),
        None,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    wait_for("no redelivery", &s, || got.lock().unwrap().len() == 2);
    let again = got.lock().unwrap()[1].clone();
    assert!(!String::from_utf8_lossy(&again.body).contains(MARK));
    assert_eq!(again.json()["issue"]["number"], 1);
    assert_eq!(
        s.db.query_one("SELECT count(*)::text FROM audit_events WHERE action = 'webhook.update' AND data->>'payload' = 'ids'"),
        "1"
    );
}

/// A CI system that isn't Slath's own learns which commit to test, and its
/// result lets the change land.
#[test]
fn conf_review_18_other_ci_systems_are_asked_to_test_what_lands() {
    let s = TestServer::start_full(&[DEMO], LOCAL);
    s.create_user("checks", PASSWORD, false);
    let token = |name: &str, scopes: &[&str]| {
        slath_tests::http::create_token(&mut s.login(name, PASSWORD), "t", scopes)
    };
    let alice = token("alice", &["repo:write", "mrs:write"]);
    let checks = token("checks", &["statuses:write"]);
    let call = |token: &str, method: &str, path: &str, body: Option<Value>| {
        let path = format!("/api/v1/repos/alice/demo{path}");
        let r = api(&s, token, method, &path, body);
        assert!(r.status < 300, "{path}: {}", r.body);
        r
    };
    let ask = |method: &str, path: &str, body| call(&alice, method, path, body);
    let write = json!({"role": "write"});
    ask("PUT", "/collaborators/checks", Some(write));
    let (port, got) = receiver(vec![200]);
    let url = format!("http://127.0.0.1:{port}/");
    let hook = json!({"url": url, "events": ["merge_queue"], "payload": "ids"});
    ask("POST", "/webhooks", Some(hook));

    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path();
    git.ok(dir, &["init", "-q", "-b", "main"]);
    for (branch, file) in [("main", "README"), ("topic", "notes")] {
        git.ok(dir, &["switch", "-qC", branch]);
        std::fs::write(dir.join(file), "x\n").unwrap();
        git.ok(dir, &["add", "."]);
        git.ok(dir, &["commit", "-qm", &format!("Add {file}")]);
        git.ok(dir, &["push", "-q", &s.url(&DEMO), branch]);
    }
    let of = |name: &str| git.ok(dir, &["rev-parse", name]).trim().to_owned();
    let (main, head) = (of("main"), of("topic"));
    let rule = json!({"pattern": "main", "required_status_contexts": ["ci"],
        "required_approvals": 0, "merge_queue_minutes": 60});
    ask("POST", "/protections", Some(rule));
    let new = json!({"source_branch": "topic", "title": format!("Notes {MARK}")});
    ask("POST", "/merge-requests", Some(new));
    let mr = || ask("GET", "/merge-requests/1", None).json();
    wait_for("no revision", &s, || mr()["revisions"] == 1);
    let passed = json!({"state": "success", "context": "ci"});
    let report = |commit: &str| {
        let path = format!("/statuses/{commit}");
        call(&checks, "POST", &path, Some(passed.clone()));
    };
    report(&head);
    let queue = json!({"expected_head_oid": head, "strategy": "merge-commit"});
    ask("POST", "/merge-requests/1/queue", Some(queue));

    wait_for("no delivery", &s, || !got.lock().unwrap().is_empty());
    let sent = got.lock().unwrap()[0].json();
    assert_eq!(
        (&sent["event"], &sent["action"]),
        (&json!("merge_queue"), &json!("candidate"))
    );
    assert_eq!(sent["merge_request"]["number"], 1, "{sent}");
    assert!(!sent.to_string().contains(MARK), "{sent}");
    let candidate = &sent["candidate"];
    assert_eq!(candidate["base"], json!(main), "{sent}");
    assert_eq!(candidate["ref"], "refs/merge-requests/1/queued", "{sent}");
    assert_eq!(candidate["merge_requests"], json!([1]), "{sent}");
    let commit = candidate["commit"].as_str().unwrap();
    git.ok(
        dir,
        &["fetch", "-q", &s.url(&DEMO), "refs/merge-requests/1/queued"],
    );
    assert_eq!(of("FETCH_HEAD"), commit);

    report(commit);
    wait_for("it hasn't landed", &s, || mr()["state"] == "merged");
    git.ok(dir, &["fetch", "-q", &s.url(&DEMO), "main"]);
    assert_eq!(of("FETCH_HEAD"), commit);
}
