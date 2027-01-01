// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the pages say about runners: whether there are enough, which jobs
//! can't get any, what one has worked on, and how one is set up.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::{Client, submit};
use slath_tests::server::{GitClient, PASSWORD, runner_bin};

use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
use crate::ci_runners::call;
use crate::ci_runs::settled;
use crate::ci_tasks::{ask_from, next, push, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const PAGE: &str = "/alice/demo/settings/ci";

const TWO: &str = "\
on: push
jobs:
  build: {runs-on: linux, steps: [{run: a}]}
  train: {runs-on: [linux, gpu], steps: [{run: b}]}
";

fn words(w: &World, user: &str, path: &str) -> String {
    let r = w.s.login(user, PASSWORD).get(path);
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    words_of(&r.body)
}

/// The words of a page, without its markup.
fn words_of(page: &str) -> String {
    let mut is_tag = false;
    let text = page.replace('<', " <").replace("&#39;", "'");
    let text = text.chars().filter(|c| {
        let was_tag = is_tag;
        is_tag = *c == '<' || (is_tag && *c != '>');
        !was_tag && !is_tag
    });
    let text: String = text.collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn conf_ci_22_labels_that_no_runner_has_are_named() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let page = || words(&w, "alice", PAGE);
    assert!(!page().contains("of the last 24 hours"));
    let runner = register(&w, &json!({"labels": ["linux"]}));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let build = next(&w.s, &runner);
    let missing = "1 job waits for linux gpu since";
    let shown = page();
    let (_, why) = shown.split_once(missing).unwrap();
    assert!(why.contains("No runner has these labels."), "{why}");
    assert!(
        shown.contains("The one job of the last 24 hours waited less than 1 s for a runner."),
        "{shown}"
    );
    // One that has them but gets nothing doesn't help.
    register(&w, &json!({"name": "big", "labels": ["gpu", "linux"]}));
    assert!(!page().contains(missing));
    w.s.db
        .execute("UPDATE runners SET is_disabled = true WHERE name = 'big'");
    let shown = page();
    assert!(shown.contains(missing));
    assert!(shown.contains("The runners with these labels get no jobs."));
    report(&w.s, &runner, &build, &end("success"));
    settled(&w.s);
}

#[test]
fn conf_ci_22_runners_next_to_the_server_are_named() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    // What the test server calls its machine.
    register(&w, &json!({"name": "near", "machine": "another"}));
    let shown = words(&w, "alice", PAGE);
    let near =
        "On the same machine as Slath, so it never gets code from people without write access.";
    assert!(shown.contains(near), "{shown}");
    let id = w.s.db.query_one("SELECT id::text FROM runners");
    let shown = words(&w, "alice", &format!("{PAGE}/runners/{id}"));
    assert!(
        shown.contains("Machine The one that Slath runs on"),
        "{shown}"
    );
    assert!(!shown.contains("Accept code from outside"), "{shown}");

    // One without containers gets nothing once it has moved there, and what
    // waits for it says so.
    let bare = json!({"name": "bare", "mode": "host", "labels": ["gpu", "linux"]});
    let bare = register(&w, &bare);
    push(&w, &git, &tmp.path().join("work"), TWO);
    let task = ask_from(&w.s, &bare, Some("another")).json()["task"].clone();
    assert_eq!(task, Value::Null);
    let shown = words(&w, "alice", PAGE);
    let (_, why) = shown.split_once("1 job waits for linux gpu since").unwrap();
    assert!(
        why.contains("The runners with these labels get no jobs."),
        "{why}"
    );
    assert!(
        why.contains("Slath runs on this machine, too, so jobs would have to run in"),
        "{why}"
    );
}

#[test]
fn conf_ci_22_runners_that_refuse_code_from_outside_are_named() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    register(&w, &json!({}));
    let workflow = "on: pull_request\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";
    open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
    let why = "The runners with these labels refuse code from outside.";
    // It waits for a person, not for a runner.
    assert!(!words(&w, "alice", PAGE).contains(why));
    assert_eq!(w.api(&w.bob, "POST", "/runs/1/approve", None).status, 200);
    settled(&w.s);
    assert!(words(&w, "alice", PAGE).contains(why));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    assert!(!words(&w, "alice", PAGE).contains(why));
}

#[test]
fn conf_ci_22_the_page_of_a_runner_says_what_it_does_and_how_it_is_set_up() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({"name": "one", "labels": ["linux"]}));
    let id = w.api(&w.alice, "GET", "/ci/runners", None).json()[0]["id"].clone();
    let path = format!("{PAGE}/runners/{}", id.as_str().unwrap());
    let shown = words(&w, "alice", &path);
    for part in [
        "No jobs in the last 24 hours.",
        "The rest is known once it has started.",
        "Not checked yet.",
        "It gets no code from people without write access",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }

    push(&w, &git, &tmp.path().join("work"), TWO);
    let build = next(&w.s, &runner);
    let tell = |path: &str, body: &Value| {
        let path = format!("/api/runner/v1/{path}");
        assert_eq!(call(&w.s, &path, Some(&runner), body).status, 200);
    };
    let about = json!({"version": "0.5.0", "jobs": 4, "containers": {
        "engine": "Podman", "version": "6.2.0", "is_rootless": true,
        "image": "debian:13", "memory_bytes": 4_294_967_296_u64, "cpu_millis": 1500,
        "processes": 4096, "disk_bytes": 21_474_836_480_u64, "may_change_users": false,
        "may_build_images": false,
    }});
    tell("about", &about);
    let checks = json!([
        {"code": "engine.works", "status": "ok"},
        {"code": "disk.low", "status": "warn"},
    ]);
    tell("checks", &json!({"checks": checks}));
    let shown = words(&w, "alice", &path);
    for part in [
        "Running 1 job",
        "1 of 4 places in use",
        "Running: build alice/demo",
        "Podman 6.2.0, without root’s rights",
        "4.0 GiB of memory, 1.5 processors, 4096 processes",
        "Little disk space is left ( disk.low )",
        "1 other check passed",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    report(&w.s, &runner, &build, &end("failure"));
    settled(&w.s);
    assert!(words(&w, "alice", &path).contains("Failed: build alice/demo"));

    // Only who manages it, and only where it belongs.
    for (user, at) in [
        ("bob", &*path),
        ("alice", "/bob/other/settings/ci/runners/x"),
    ] {
        assert_eq!(w.s.login(user, PASSWORD).get(at).status, 404, "{user} {at}");
    }
    w.s.create_user("boss", PASSWORD, true);
    let elsewhere = format!("/-/admin/ci/runners/{}", id.as_str().unwrap());
    assert_eq!(w.s.login("boss", PASSWORD).get(&elsewhere).status, 404);
}

/// The ID of the only runner.
fn only(w: &World) -> String {
    let runners = w.api(&w.alice, "GET", "/ci/runners", None).json();
    runners[0]["id"].as_str().unwrap().to_owned()
}

#[test]
fn conf_ci_22_a_test_job_needs_no_repository_and_opens_nothing() {
    let config = CONFIG.replace("true\n", "true\ntask_idle_timeout = \"6s\"\n");
    let w = World::start_with(&config);
    let runner = register(&w, &json!({}));
    let path = format!("{PAGE}/runners/{}", only(&w));
    let mut alice = w.s.login("alice", PASSWORD);
    let start = |alice: &mut Client| {
        let r = submit(alice, &path, &path, &[("do", "test")]);
        let body = words_of(&r.body);
        (r.status, body)
    };
    assert_eq!(next(&w.s, &runner), Value::Null);
    assert_eq!(start(&mut alice).0, 303);
    assert!(words(&w, "alice", &path).contains("Waiting for a runner"));
    let test = next(&w.s, &runner);
    assert_eq!(test["job"]["name"], "Test job");
    assert_eq!(
        (&test["secrets"], &test["contexts"]),
        (&json!({}), &json!({}))
    );
    let token = test["token"].as_str().unwrap();
    let r = w.s.client().api("GET", "/api/v1/user", Some(token), None);
    assert_eq!(r.status, 401, "{}", r.body);
    // Pressed again, it goes on.
    assert_eq!(start(&mut alice).0, 303);
    assert_eq!(next(&w.s, &runner), Value::Null);

    let other = register(&w, &json!({"name": "other"}));
    let said = json!({"from": 0, "rows": [{"at_ms": 5, "step": 0, "text": "<b>\u{1b}hi"}],
        "steps": [{"step": 0, "state": {"running": {"started_ms": 1}}}]});
    assert_eq!(report(&w.s, &other, &test, &said).1, "drop");
    assert_eq!(
        report(&w.s, &runner, &test, &said),
        (1, "continue".to_owned())
    );
    // It may come twice.
    assert_eq!(
        report(&w.s, &runner, &test, &said),
        (1, "continue".to_owned())
    );
    let part = [("HX-Request", "true"), ("HX-Request-Type", "partial")];
    let r = alice.get_with(&path, &part);
    assert!(r.body.contains("&#60;b&#62;hi\n") || r.body.contains("&#60;b&#62;hi<"));
    assert_eq!(r.body.matches("&#60;b&#62;hi").count(), 1, "{}", r.body);
    assert!(r.body.contains("every 2s") && !r.body.contains("<html"));
    let mut last = end("success");
    last["from"] = json!(1);
    report(&w.s, &runner, &test, &last);
    let r = alice.get_with(&path, &part);
    assert!(words_of(&r.body).contains("Succeeded"), "{}", r.body);
    assert!(!r.body.contains("every 2s"), "{}", r.body);

    // One whose runner says nothing anymore isn't waited for.
    assert_eq!(start(&mut alice).0, 303);
    next(&w.s, &runner);
    w.s.db
        .execute("UPDATE runner_tests SET last_report_at = now() - interval '1 day'");
    let waiting = Instant::now();
    while !words(&w, "alice", &path).contains("The runner stopped reporting.") {
        assert!(waiting.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(500));
    }

    w.s.db.execute("UPDATE runners SET is_disabled = true");
    let (status, body) = start(&mut alice);
    assert_eq!(status, 422);
    assert!(body.contains("It gets no jobs"), "{body}");
    w.s.db
        .execute("UPDATE runners SET is_disabled = false, is_ephemeral = true");
    assert_eq!(start(&mut alice).0, 422);
    let mut bob = w.s.login("bob", PASSWORD);
    let r = submit(&mut bob, "/-/settings/profile", &path, &[("do", "test")]);
    assert_eq!(r.status, 404);
}

/// Runs what the page shows as a person would, with only the page to see
/// how far it is, until a test job has finished.
fn set_up(mode: &str, settings: &str) {
    let w = World::start_with("[ci]\nenabled = true\n");
    let machine = tempfile::tempdir().unwrap();
    let state = machine.path().join("state");
    let config = machine.path().join("config.toml");
    std::fs::write(&config, format!("state_dir = {state:?}\n{settings}")).unwrap();
    let mut alice = w.s.login("alice", PASSWORD);
    let r = submit(
        &mut alice,
        PAGE,
        &format!("{PAGE}/runners"),
        &[("mode", mode)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, command) = r.body.split_once("<code id=\"register-runner\">").unwrap();
    let command = words_of(command.split_once("</code>").unwrap().0).replace("&amp;", "&");
    let (_, steps) = r.body.split_once("id=\"runner-setup\"").unwrap();
    let (_, steps) = steps.split_once("hx-get=\"").unwrap();
    let steps = steps.split_once('"').unwrap().0.to_owned();

    // The program that the machine has is this one, with a configuration
    // that isn't the machine's own.
    let program = machine.path().join("slath-runner");
    let script = format!(
        "#!/bin/sh\nexec '{}' --config '{}' \"$@\"\n",
        runner_bin().display(),
        config.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let log = std::fs::File::create(machine.path().join("log")).unwrap();
    let path = std::env::var("PATH").unwrap();
    let mut shell = Command::new("setsid")
        .args(["sh", "-c", &command])
        .env("PATH", format!("{}:{path}", machine.path().display()))
        .env_remove("GITHUB_ACTIONS")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let part = [("HX-Request", "true"), ("HX-Request-Type", "partial")];
        let mut until = |path: &str, is_there: &dyn Fn(&str) -> bool| {
            let start = Instant::now();
            loop {
                let r = alice.get_with(path, &part);
                assert_eq!(r.status, 200, "{}", r.body);
                if is_there(&r.body) {
                    return r.body;
                }
                let said = || std::fs::read_to_string(machine.path().join("log")).unwrap();
                let waited = start.elapsed();
                assert!(waited < Duration::from_secs(120), "{}\n{}", r.body, said());
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        let shown = until(&steps, &|part| part.contains("Run a test job"));
        assert_eq!(shown.matches("Done: ").count(), 3, "{shown}");
        let (_, own) = shown.split_once("action=\"").unwrap();
        let own = own.split_once('"').unwrap().0;
        let r = submit(
            &mut w.s.login("alice", PASSWORD),
            own,
            own,
            &[("do", "test")],
        );
        assert_eq!(r.status, 303, "{}", r.body);
        let shown = until(own, &|part| !part.contains("every 2s"));
        let shown = words_of(&shown);
        for part in ["Succeeded", "Slath can run jobs here.", "Linux"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
    }));
    // The shell has become the leader of a group of its own.
    let group = format!("-{}", shell.id());
    let _ = Command::new("kill").args(["-TERM", "--", &group]).status();
    let _ = shell.wait();
    assert!(state.exists());
    if let Err(why) = done {
        std::panic::resume_unwind(why);
    }
}

#[test]
fn conf_ci_22_the_commands_and_the_page_lead_to_a_test_job() {
    set_up("host", "");
}

#[test]
#[ignore = "needs a container engine: just test-runner"]
fn conf_ci_22_the_commands_and_the_page_lead_to_a_test_job_in_a_container() {
    let engine = std::env::var("SLATH_ENGINE").unwrap_or_else(|_| "podman".to_owned());
    set_up(
        "container",
        &format!("[container]\nengine = \"{engine}\"\nimage = \"busybox:1.37\"\n"),
    );
}

/// Administrators can be told when jobs wait for too long.
#[test]
fn metrics_say_how_many_jobs_wait() {
    let listen = format!("127.0.0.1:{}", slath_tests::server::free_port());
    let env = [("SLATH__SERVER__METRICS_LISTEN", listen.as_str())];
    let w = World::start_env(CONFIG, &env);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), TWO);
    w.s.db.execute(
        "UPDATE ci_jobs SET queued_at = now() - interval '5 minutes' WHERE name = 'train'",
    );
    let start = Instant::now();
    loop {
        let all = Client::new(&format!("http://{listen}"))
            .get("/metrics")
            .body;
        let value = |name: &str| {
            let line = all.lines().find(|l| l.starts_with(name));
            line.and_then(|l| l.split_once("} ")?.1.parse::<i64>().ok())
        };
        if value("slath_ci_jobs{state=\"queued\"") == Some(2) {
            assert_eq!(value("slath_ci_jobs{state=\"running\""), Some(0), "{all}");
            let wait = value("slath_ci_longest_wait_seconds").unwrap();
            assert!((300..360).contains(&wait), "{all}");
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(40), "{all}");
        std::thread::sleep(Duration::from_millis(500));
    }
}
