// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A runner whose part a test server plays itself, for pages with runs whose
//! output and times are known.

use serde_json::{Value, json};

use crate::server::TestServer;

pub struct CiRunner<'a> {
    server: &'a TestServer,
    credential: String,
}

/// An artifact: its name, that of its file if it's just one, and the content.
pub type Kept<'a> = (&'a str, Option<&'a str>, &'a [u8]);

impl<'a> CiRunner<'a> {
    /// One for `of`, such as `repos/alice/demo` or `orgs/acme`.
    pub fn register(server: &'a TestServer, token: &str, of: &str, name: &str) -> Self {
        let path = format!("/api/v1/{of}/ci/runners/registration-token");
        let r = server.client().api("POST", &path, Some(token), None);
        assert_eq!(r.status, 201, "{}", r.body);
        let mut runner = Self {
            server,
            credential: String::new(),
        };
        let register = json!({
            "token": r.json()["token"], "name": name, "version": "0.5.0", "os": "linux",
            "arch": "x86_64", "labels": ["linux"], "mode": "container",
        });
        let answer = runner.call("register", None, &register);
        runner.credential = answer["credential"].as_str().unwrap().to_owned();
        runner
    }

    /// What it says about its containers, and what its check found.
    pub fn tell(&self, about: &Value, checks: &Value) {
        let credential = Some(self.credential.as_str());
        self.call("about", credential, about);
        self.call("checks", credential, &json!({"checks": checks}));
    }

    fn call(&self, path: &str, credential: Option<&str>, body: &Value) -> Value {
        let version = [("slath-runner-protocol", "1")];
        let path = format!("/api/runner/v1/{path}");
        let mut c = self.server.client();
        let r = c.api_with("POST", &path, credential, Some(body), &version);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.json()
    }

    /// Uploads an artifact: a file with a name, or an archive.
    fn keep(&self, task: &Value, (name, file, content): Kept<'_>) {
        use sha2::Digest as _;
        let hash = sha2::Sha256::digest(content);
        let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        let mut query = vec![("name", name), ("sha256", &hash)];
        query.extend(file.map(|file| ("file", file)));
        let path = format!(
            "/api/runner/v1/tasks/{}/artifacts?{}",
            task["id"].as_str().unwrap(),
            crate::http::form_encode(&query)
        );
        let credential = format!("Bearer {}", self.credential);
        let headers = [
            ("slath-runner-protocol", "1"),
            ("authorization", &credential),
        ];
        let body = Some(("application/octet-stream", content.to_vec()));
        let r = self.server.client().request("POST", &path, &headers, body);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
    }

    /// Takes the next job and reports lines (step and text), steps, and
    /// whether it succeeded, if it has ended.
    pub fn work(
        &self,
        name: &str,
        (lines, kept): (&[(u32, &str)], &[Kept<'_>]),
        steps: &Value,
        succeeded: Option<bool>,
    ) {
        let credential = Some(self.credential.as_str());
        let start = std::time::Instant::now();
        let task = loop {
            let next = json!({"version": "0.5.0", "free": 1});
            let task = self.call("tasks/next", credential, &next)["task"].clone();
            if !task.is_null() {
                break task;
            }
            assert!(start.elapsed().as_secs() < 30, "no job for {name}");
        };
        assert_eq!(task["job"]["name"], name);
        for artifact in kept {
            self.keep(&task, *artifact);
        }
        let rows: Vec<Value> = (1..)
            .zip(lines)
            .map(|(n, (step, text))| json!({"at_ms": n * 100, "step": step, "text": text}))
            .collect();
        let end = succeeded.map(|succeeded| {
            let result = if succeeded { "success" } else { "failure" };
            json!({"result": result, "message": null})
        });
        let report = json!({"from": 0, "rows": rows, "steps": steps, "end": end});
        let path = format!("tasks/{}/report", task["id"].as_str().unwrap());
        self.call(&path, credential, &report);
    }
}

/// The state of a step that has ended, for [`CiRunner::work`].
pub fn step(number: u32, started_ms: u32, took_ms: u32, outcome: &str) -> Value {
    json!({"step": number, "state": {"finished":
        {"started_ms": started_ms, "took_ms": took_ms, "outcome": outcome}}})
}
