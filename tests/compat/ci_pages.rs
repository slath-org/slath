// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of CI runs, as a browser gets them without scripts, and the
//! parts that a page asks for while a job runs.

use serde_json::{Value, json};
use slath_tests::http::{Client, Resp, submit};
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_reports::report;
use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const WORKFLOW: &str = "\
name: Checks
on: push
jobs:
  a:
    runs-on: linux
    steps:
      - {name: Build it, run: make}
      - {name: Test it, run: make test}
  b:
    needs: a
    runs-on: linux
    steps: [{run: make install}]
";

const RUNS: &str = "/alice/demo/runs";
const RUN: &str = "/alice/demo/runs/1";
const JOB: &str = "/alice/demo/runs/1/jobs/a";

fn row(step: u32, text: &str) -> Value {
    json!({"at_ms": 5, "step": step, "text": text})
}

/// A part of a page, as htmx asks for it.
pub(crate) fn part(c: &mut Client, path: &str) -> Resp {
    let r = c.get_with(
        path,
        &[("HX-Request", "true"), ("HX-Request-Type", "partial")],
    );
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    assert!(!r.body.contains("<html"), "{path} is a whole page");
    r
}

#[test]
fn conf_ci_04_pages_show_a_run_while_it_goes_on_and_after_it() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut carol = w.s.login("carol", PASSWORD);
    let menu = format!("href=\"{RUNS}\"");
    // Without a run, there's nothing in the menu, but the page is there.
    assert!(!carol.get("/alice/demo").body.contains(&menu));
    assert!(carol.get(RUNS).body.contains("No runs yet."));

    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let task = next(&w.s, &runner);
    assert!(carol.get("/alice/demo").body.contains(&menu));
    let list = carol.get(RUNS).body;
    assert!(
        list.contains(&format!("href=\"{RUN}\"><bdi>change</bdi>")) && list.contains("Checks"),
        "{list}"
    );
    let r = carol.get(&format!("{RUNS}?state=success"));
    assert!(r.body.contains("No runs in this state."));

    // It asks for itself again, and `b` has no page so far.
    let polls = format!("hx-get=\"{RUN}\"");
    for body in [carol.get(RUN).body, part(&mut carol, RUN).body] {
        assert!(
            body.contains(&polls) && body.contains(&format!("href=\"{JOB}\"")),
            "{body}"
        );
        assert!(
            body.contains("Needs a") && !body.contains("jobs/b"),
            "{body}"
        );
    }
    let lines = [
        row(0, "\u{1b}[32mcompiled\u{1b}[0m <script>alert(1)</script>"),
        row(1, "##[error]one \u{202e}test"),
    ];
    let running = json!({
        "from": 0, "end": null, "rows": lines,
        "steps": [
            {"step": 0, "state": {"finished": {"started_ms": 0, "took_ms": 900, "outcome": "success"}}},
            {"step": 1, "state": {"running": {"started_ms": 900}}},
        ],
    });
    report(&w.s, &runner, &task, &running);
    let page = carol.get(JOB).body;
    for shown in [
        "<span class=\"ansi-green\">compiled</span> &lt;script&gt;alert(1)",
        "class=\"log-error\"",
        "one [U+202E]test",
        "id=\"L2\"",
    ] {
        assert!(page.contains(shown), "{shown}: {page}");
    }
    // The page asks for what comes after the last line, and gets only that.
    let more = format!("{JOB}?step=all&#38;after=2");
    assert!(page.contains(&more), "{page}");
    let r = part(&mut carol, &format!("{JOB}?step=all&after=2"));
    assert!(
        r.body.contains(&more) && !r.body.contains("id=\"L2\""),
        "{}",
        r.body
    );

    let ended = json!({
        "from": 2, "rows": [row(1, "gave up")],
        "steps": [
            {"step": 1, "state": {"finished": {"started_ms": 900, "took_ms": 5, "outcome": "failure"}}},
        ],
        "end": {"result": "failure", "message": null},
    });
    report(&w.s, &runner, &task, &ended);
    settled(&w.s);
    let r = part(&mut carol, &format!("{JOB}?step=all&after=2"));
    assert!(
        r.body.contains("gave up") && !r.body.contains("hx-get"),
        "{}",
        r.body
    );
    // Now it starts with the step that failed.
    let page = carol.get(JOB).body;
    assert!(
        page.contains("gave up") && !page.contains("compiled</span>"),
        "{page}"
    );
    assert!(
        carol
            .get(&format!("{JOB}?step=1"))
            .body
            .contains("compiled</span>")
    );
    assert!(!page.contains("hx-trigger=\"load") && !carol.get(RUN).body.contains(&polls));
    let r = carol.get(&format!("{JOB}/log.txt?step=2"));
    assert_eq!(
        (r.status, r.body.as_str()),
        (200, "##[error]one \u{202e}test\ngave up\n")
    );
    assert_eq!(r.header("content-type"), Some("text/plain; charset=utf-8"));
}

#[test]
fn conf_ci_04_pages_of_runs_do_not_exist_for_others() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    next(&w.s, &runner);
    let log = format!("{JOB}/log.txt");
    for mut c in [w.s.login("dave", PASSWORD), w.s.client()] {
        for path in [RUNS, RUN, JOB, &log] {
            assert_eq!(c.get(path).status, 404, "{path}");
        }
    }
    let mut carol = w.s.login("carol", PASSWORD);
    for path in [
        "/alice/demo/runs/2",
        "/alice/demo/runs/1/jobs/c",
        "/alice/demo/runs/1/jobs/a.1",
    ] {
        assert_eq!(carol.get(path).status, 404, "{path}");
    }
}

#[test]
fn conf_ci_04_a_check_leads_to_its_job() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let commit = w.s.db.query_one("SELECT commit_oid FROM workflow_runs");
    let mut carol = w.s.login("carol", PASSWORD);
    let page = format!("/alice/demo/commit/{commit}");
    let link = format!("<a href=\"{JOB}\">ci/Checks/a</a>");
    let mut statuses = || {
        let page = carol.get(&page).body;
        let path = format!("/commits/{commit}/statuses");
        let listed = w.api(&w.carol, "GET", &path, None).json();
        (page.contains(&link), listed[0].clone())
    };
    let (is_linked, status) = statuses();
    assert!(is_linked, "{status}");
    assert_eq!(status["run"], json!({"number": 1, "job": "a"}));
    let url = status["target_url"].as_str().unwrap();
    assert!(url.starts_with("http") && url.ends_with(JOB), "{url}");
    // The check stays when its run is removed, without a link into nothing.
    w.s.db.execute("DELETE FROM workflow_runs");
    let (is_linked, status) = statuses();
    assert!(!is_linked);
    assert_eq!(status["state"], "pending");
    assert_eq!(
        (&status["run"], &status["target_url"]),
        (&Value::Null, &Value::Null)
    );
}

#[test]
fn conf_ci_04_a_run_is_cancelled_on_its_page() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let cancel = format!("{RUN}/cancel");
    let state = || w.s.db.query_one("SELECT state FROM workflow_runs");
    // Who can only read has no button, and it wouldn't work.
    let mut carol = w.s.login("carol", PASSWORD);
    assert!(!carol.get(RUN).body.contains(&cancel));
    let r = submit(&mut carol, "/alice/demo", &cancel, &[]);
    assert_eq!((r.status, state().as_str()), (403, "running"));
    let mut bob = w.s.login("bob", PASSWORD);
    assert!(bob.get(RUN).body.contains(&cancel));
    // Nor does a request from another site.
    assert_eq!(
        (bob.post_form(&cancel, &[]).status, state().as_str()),
        (403, "running")
    );
    let r = submit(&mut bob, RUN, &cancel, &[]);
    assert_eq!((r.status, r.header("location")), (303, Some(RUN)));
    settled(&w.s);
    assert_eq!(state(), "cancelled");
    let page = bob.get(RUN).body;
    assert!(
        page.contains("Cancelled") && !page.contains(&cancel),
        "{page}"
    );
}

/// Three runs took 10 minutes for each of the two jobs.
#[test]
fn conf_ci_23_pages_say_how_long_a_run_may_still_take() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut carol = w.s.login("carol", PASSWORD);
    let runner = register(&w, &json!({}));
    let ended = json!({"from": 0, "rows": [], "steps": [],
        "end": {"result": "success", "message": null}});
    let mut texts = |number: u32| {
        let run = format!("{RUNS}/{number}");
        [part(&mut carol, &run), carol.get(&format!("{run}/jobs/a"))].map(|r| r.body)
    };
    let change = |number: u32| {
        let workflow = format!("{WORKFLOW}# {number}\n");
        push(&w, &git, &tmp.path().join("work"), &workflow);
    };
    for number in 1..=3 {
        change(number);
        let task = next(&w.s, &runner);
        // Two are too few to say anything.
        for body in texts(number) {
            assert!(
                !body.contains(" left") && !body.contains("usually"),
                "{body}"
            );
        }
        report(&w.s, &runner, &task, &ended);
        settled(&w.s);
        report(&w.s, &runner, &next(&w.s, &runner), &ended);
        settled(&w.s);
    }
    w.s.db.execute(
        "UPDATE ci_jobs SET queued_at = finished_at - interval '10 minutes',
             started_at = finished_at - interval '10 minutes'",
    );
    change(4);
    next(&w.s, &runner);
    let api = |of: &dyn Fn(&Value) -> Value| {
        let path = "/api/v1/repos/alice/demo/runs/4";
        of(&w.s.client().api("GET", path, Some(&w.alice), None).json())
    };
    let left = api(&|run| run["estimate"].clone());
    let seconds = left["most_seconds_left"].as_i64().unwrap();
    assert!((1140..=1200).contains(&seconds), "{left}");
    assert_eq!(left["least_seconds_left"], seconds);
    assert_eq!(left["is_overdue"], false);
    let [run, job] = texts(4);
    assert!(run.contains("about 20 min left"), "{run}");
    assert!(
        run.contains("about 10 min left") && run.contains("run-bar-left"),
        "{run}"
    );
    assert!(job.contains("about 10 min left"), "{job}");

    // It takes longer than usual, and the other one still comes.
    w.s.db.execute(
        "UPDATE ci_jobs SET started_at = now() - interval '11 minutes' WHERE state = 'running'",
    );
    let late = json!({"least_seconds_left": 0, "most_seconds_left": 0, "is_overdue": true});
    assert_eq!(
        api(&|run| run["jobs"][0]["tasks"][0]["estimate"].clone()),
        late
    );
    let [run, job] = texts(4);
    assert!(run.contains("usually 10 min"), "{run}");
    assert!(
        run.contains("about 10 min left") && !run.contains("run-bar-left"),
        "{run}"
    );
    assert!(job.contains("usually 10 min"), "{job}");
    // One that's over says only how long it took.
    let [run, _] = texts(3);
    assert!(
        !run.contains(" left") && run.contains("10 min 0 s"),
        "{run}"
    );
}
