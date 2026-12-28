// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `actions/upload-artifact` and `actions/download-artifact`, with a server
//! that only keeps artifacts.
#![allow(clippy::unwrap_used)]

// Not everything in it is for these tests.
#[allow(dead_code)]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Done, Job, printed, run};
use serde_json::{Value, json};
use slath_runner_lib::client::Server;

#[derive(Default)]
struct Kept {
    artifacts: Vec<(Value, Vec<u8>)>,
    /// What was asked for, without the names of files.
    calls: Vec<String>,
    /// How often it says that it's away.
    is_away: usize,
    /// The methods with which it hangs up once, halfway through a file.
    hangs_up: Vec<&'static str>,
}

impl Kept {
    fn hangs_up(&mut self, method: &str) -> bool {
        let at = self.hangs_up.iter().position(|known| *known == method);
        at.map(|at| self.hangs_up.remove(at)).is_some()
    }
}

/// A server for one job, and what it keeps.
fn server(is_away: usize) -> (Server, Arc<Mutex<Kept>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let kept = Arc::new(Mutex::new(Kept {
        is_away,
        ..Kept::default()
    }));
    let all = kept.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(&stream.unwrap(), &mut all.lock().unwrap());
        }
    });
    (Server::new(&url, None).unwrap(), kept)
}

/// Answers one request and hangs up.
fn answer(mut stream: &TcpStream, kept: &mut Kept) {
    let mut from = BufReader::new(stream);
    let mut lines = from.by_ref().lines().map(Result::unwrap);
    let first = lines.next().unwrap();
    let headers: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
    let header = |name: &str| {
        let found = headers.iter().filter_map(|line| line.split_once(": "));
        let mut found = found.filter(|(known, _)| known.eq_ignore_ascii_case(name));
        found.next().map(|(_, value)| value.to_owned())
    };
    let mut parts = first.split(' ');
    let (method, address) = (parts.next().unwrap(), parts.next().unwrap());
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let asked = |name: &str| {
        let mut all = query.split('&').filter_map(|pair| pair.split_once('='));
        all.find(|(known, _)| *known == name)
            .map(|(_, v)| v.to_owned())
    };
    kept.calls.push(format!("{method} {path}"));
    let (status, content) = if kept.is_away > 0 {
        kept.is_away -= 1;
        ("503 Service Unavailable", Vec::new())
    } else if method == "POST" {
        let name = asked("name").unwrap();
        if kept
            .artifacts
            .iter()
            .any(|(known, _)| known["name"] == name)
        {
            // Before the content comes.
            let problem = json!({"errors": [{"message": "There's one already."}]});
            (
                "422 Unprocessable Content",
                problem.to_string().into_bytes(),
            )
        } else {
            assert_eq!(header("expect").as_deref(), Some("100-continue"));
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
            let size: usize = header("content-length").unwrap().parse().unwrap();
            let mut content = vec![0; size];
            if kept.hangs_up(method) {
                from.read_exact(&mut content[..size / 2]).unwrap();
                return;
            }
            from.read_exact(&mut content).unwrap();
            let artifact = json!({
                "id": kept.artifacts.len().to_string(), "name": name, "file": asked("file"),
                "size": size, "sha256": asked("sha256"),
            });
            kept.artifacts.push((artifact.clone(), content));
            ("200 OK", artifact.to_string().into_bytes())
        }
    } else if path.ends_with("/artifacts") {
        let all: Vec<&Value> = kept
            .artifacts
            .iter()
            .map(|(artifact, _)| artifact)
            .collect();
        (
            "200 OK",
            json!({ "artifacts": all }).to_string().into_bytes(),
        )
    } else {
        let id: usize = path.rsplit('/').next().unwrap().parse().unwrap();
        ("200 OK", kept.artifacts[id].1.clone())
    };
    let size = content.len();
    let sent = if path.contains("/artifacts/") && kept.hangs_up(method) {
        size / 2
    } else {
        size
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nslath-runner-protocol: 1\r\ncontent-length: {size}\r\n\
         connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&content[..sent]).unwrap();
}

fn uses(action: &str, with: &Value) -> Value {
    let with = with.as_object().unwrap().iter();
    let with: Vec<Value> = with
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let action = json!({ "built_in": format!("actions/{action}-artifact") });
    json!({"action": {"use": {"action": action, "with": with}}})
}

fn job(steps: &[Value], server: Server) -> Done {
    let mut job = Job::new(&Value::Array(steps.to_vec()));
    job.store = Some(Arc::new(server));
    job.run()
}

#[test]
fn conf_ci_10_files_go_to_the_server_and_back() {
    let (server, kept) = server(1);
    let done = job(
        &[
            run(
                "mkdir -p out/bin; echo a > out/a; echo b > out/bin/b; chmod +x out/bin/b\n\
                 head -c 9000000 /dev/urandom > large; cksum < large > ../temp/large",
            ),
            uses("upload", &json!({"name": "both", "path": "out"})),
            uses("upload", &json!({"name": "large", "path": "large"})),
            uses("download", &json!({"path": "all"})),
            run(
                "cat all/both/a all/both/bin/b; test -x all/both/bin/b && echo runs\n\
                 cksum < all/large/large | cmp - ../temp/large && echo same",
            ),
            uses("download", &json!({"name": "both"})),
            uses(
                "download",
                &json!({"pattern": "l*", "merge-multiple": "true", "path": "x"}),
            ),
            run("cat a; ls x"),
        ],
        server,
    );
    let lines = printed(&done);
    let kinds: Vec<&str> = lines
        .iter()
        .map(|line| line.split(" in ").next().unwrap())
        .collect();
    let expected = [
        "Uploaded `both`: 2 files,",
        "Uploaded `large`: 1 file, 8.6 MiB,",
        "Downloaded `both`: 2 files,",
        "Downloaded `large`: 1 file, 8.6 MiB,",
        "a",
        "b",
        "runs",
        "same",
        "Downloaded `both`: 2 files,",
        "Downloaded `large`: 1 file, 8.6 MiB,",
        "a",
        "large",
    ];
    assert_eq!(kinds.len(), expected.len(), "{lines:#?}");
    for (line, expected) in kinds.iter().zip(expected) {
        assert!(line.starts_with(expected), "{line} {expected}");
    }
    let kept = kept.lock().unwrap();
    assert_eq!(kept.artifacts[1].0["file"], "large");
    // The server was away once.
    assert_eq!(
        kept.calls[..2],
        ["POST /api/runner/v1/tasks/1/artifacts"; 2]
    );
}

#[test]
fn conf_ci_10_a_transfer_that_breaks_off_is_repeated() {
    let (server, kept) = server(0);
    kept.lock().unwrap().hangs_up = vec!["POST", "GET"];
    let done = job(
        &[
            // So large that it goes in several parts.
            run("head -c 19000000 /dev/urandom > large"),
            uses("upload", &json!({"name": "large", "path": "large"})),
            uses("download", &json!({"name": "large", "path": "to"})),
            run("cmp large to/large && echo same"),
        ],
        server,
    );
    let lines = printed(&done);
    assert_eq!(lines.last(), Some(&"same"), "{lines:#?}");
    let kept = kept.lock().unwrap();
    let count = |method: &str| {
        let calls = kept.calls.iter();
        calls.filter(|call| call.starts_with(method)).count()
    };
    assert!(kept.hangs_up.is_empty());
    // One of the latter asks what there is.
    assert_eq!((count("POST"), count("GET")), (2, 3));
}

#[test]
fn conf_ci_10_what_cant_be_uploaded_or_found_is_said() {
    let (server, kept) = server(0);
    let ignored = |action: &str, with: Value| {
        let mut step = uses(action, &with);
        step["continue_on_error"] = json!("true");
        step
    };
    let done = job(
        &[
            run("touch a; echo 1 > .env"),
            ignored("upload", json!({"path": "a"})),
            ignored("upload", json!({"path": "a"})),
            ignored("upload", json!({"path": "b"})),
            ignored(
                "upload",
                json!({"path": ".env", "if-no-files-found": "error"}),
            ),
            ignored("upload", json!({"path": "a", "name": "a/b"})),
            ignored("download", json!({"name": "b"})),
            ignored("download", json!({"pattern": "{a,b}"})),
            ignored("download", json!({"pattern": "b*"})),
        ],
        server,
    );
    let log = done.log.join("\n");
    for part in [
        "There's one already.",
        "##[warning]There are no files to upload.",
        "##[error]There are no files to upload. Those whose name starts with a dot need",
        "Its name can't contain",
        "This run has no artifact `b`. It has `artifact`.",
        "only `*` and `?`",
        "This run has no such artifacts.",
    ] {
        assert!(log.contains(part), "{part}: {log}");
    }
    assert_eq!(kept.lock().unwrap().artifacts.len(), 1);
}

#[test]
fn conf_ci_01_a_job_that_waits_for_the_server_can_be_cancelled() {
    let (server, _) = server(1000);
    let mut job = Job::new(&json!([
        run("touch a"),
        uses("upload", &json!({"path": "a"})),
    ]));
    job.store = Some(Arc::new(server));
    job.cancel_after = Some(Duration::from_secs(2));
    let done = job.run();
    assert_eq!(done.outcomes, ["Success", "Cancelled"]);
    assert!(done.took < Duration::from_secs(20));
}
