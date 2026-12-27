// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The logs of CI jobs and the steps in a run, as people and agents read
//! them while a job runs.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::{DEMO, GitClient, slath_bin};

use crate::ci_reports::report;
use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::eventually;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const WORKFLOW: &str = "\
on: push
jobs:
  a:
    runs-on: linux
    steps:
      - {name: 'Build ${{ github.ref_name }}', run: make}
      - run: |

          make test
          make lint
      - uses: actions/checkout@v6
";

struct Reader<'a> {
    w: &'a World,
    path: String,
}

impl Reader<'_> {
    fn get(&self, token: Option<&str>, rest: &str, range: Option<&str>) -> Resp {
        let mut headers = Vec::new();
        headers.extend(range.map(|range| ("Range", range)));
        let path = format!("{}{rest}", self.path);
        let mut c = self.w.s.client();
        c.api_with("GET", &path, token, None, &headers)
    }

    fn read(&self, rest: &str) -> String {
        let r = self.get(Some(&self.w.carol), rest, None);
        assert_eq!(r.status, 200, "{rest}: {}", r.body);
        r.body
    }
}

#[test]
fn conf_ci_04_a_log_is_read_whole_in_part_and_as_it_grows() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let run = || w.api(&w.carol, "GET", "/runs/1", None).json()["jobs"][0]["tasks"][0].clone();
    let states = |task: &Value| -> Vec<String> {
        let steps = task["steps"].as_array().unwrap().iter();
        let shown = steps.map(|s| format!("{} {} {}", s["number"], s["name"], s["state"]));
        shown.map(|step| step.replace('"', "")).collect()
    };
    let waiting = [
        "1 Build main waiting",
        "2 Run make test waiting",
        "3 Run actions/checkout waiting",
    ];
    assert_eq!(states(&run()), waiting);
    let log = Reader {
        w: &w,
        path: "/api/v1/repos/alice/demo/runs/1/jobs/a/log.txt".to_owned(),
    };
    assert_eq!(run()["id"], "a");
    // Nothing was printed so far.
    assert_eq!(log.read(""), "");
    assert_eq!(log.get(Some(&w.carol), "", Some("bytes=0-")).status, 416);

    let task = next(&w.s, &runner);
    let row = |step: Option<u32>, text: &str| json!({"at_ms": 1200, "step": step, "text": text});
    let first = json!({
        "from": 0, "end": null,
        "rows": [row(None, "Fetched it"), row(Some(0), "compiling ä"), row(Some(0), "done")],
        "steps": [
            {"step": 0, "state": {"finished": {"started_ms": 0, "took_ms": 900, "outcome": "success"}}},
            {"step": 1, "state": {"running": {"started_ms": 900}}},
        ],
    });
    report(&w.s, &runner, &task, &first);
    let text = "Fetched it\ncompiling ä\ndone\n";
    let r = log.get(Some(&w.carol), "", None);
    assert_eq!((r.status, r.body.as_str()), (200, text));
    assert_eq!(r.header("content-type"), Some("text/plain; charset=utf-8"));
    assert_eq!(r.header("accept-ranges"), Some("bytes"));
    let now = run();
    assert_eq!(
        states(&now)[..2],
        ["1 Build main success", "2 Run make test running"]
    );
    let size = now["log_bytes"].as_u64().unwrap();
    assert_eq!(size, text.len() as u64);

    let second = json!({
        "from": 3, "rows": [row(Some(1), "test 1"), row(Some(1), "test 2 failed"), row(None, "end")],
        "steps": [
            {"step": 1, "state": {"finished": {"started_ms": 900, "took_ms": 5, "outcome": "failure"}}},
        ],
        "end": {"result": "failure", "message": "It didn't work."},
    });
    report(&w.s, &runner, &task, &second);
    // Only what's new.
    let r = log.get(Some(&w.carol), "", Some(&format!("bytes={size}-")));
    assert_eq!(
        (r.status, r.body.as_str()),
        (206, "test 1\ntest 2 failed\nend\n")
    );
    let all = size + r.body.len() as u64;
    let place = format!("bytes {size}-{}/{all}", all - 1);
    assert_eq!(r.header("content-range"), Some(place.as_str()));
    let r = log.get(Some(&w.carol), "", Some(&format!("bytes={all}-")));
    assert_eq!(r.status, 416);
    assert_eq!(
        r.header("content-range"),
        Some(format!("bytes */{all}").as_str())
    );

    // The end of the step that failed, as an agent asks for it.
    let ended = run();
    let expected = [
        "1 Build main success",
        "2 Run make test failure",
        "3 Run actions/checkout skipped",
    ];
    assert_eq!(states(&ended), expected);
    assert_eq!(ended["message"], "It didn't work.");
    assert_eq!(log.read("?step=2&tail=1"), "test 2 failed\n");
    assert_eq!(log.read("?step=1"), "compiling ä\ndone\n");
    assert_eq!(log.read("?tail=2"), "test 2 failed\nend\n");
    for nothing in ["?step=3", "?step=99", "?step=4294967295", "?tail=0"] {
        assert_eq!(log.read(nothing), "", "{nothing}");
    }
    let r = log.get(Some(&w.carol), "?step=0", None);
    assert_eq!(r.status, 422, "{}", r.body);
    let r = log.get(Some(&w.carol), "?step=2", Some("bytes=-7"));
    assert_eq!((r.status, r.body.as_str()), (206, "failed\n"));
}

#[test]
fn conf_ci_04_the_log_of_a_private_repository_does_not_exist_for_others() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let task = next(&w.s, &runner);
    let rows = json!([{"at_ms": 1, "step": 0, "text": "a line"}]);
    report(
        &w.s,
        &runner,
        &task,
        &json!({"from": 0, "end": null, "rows": rows}),
    );
    let other = json!({"namespace": "alice", "name": "other", "visibility": "public"});
    let r =
        w.s.client()
            .api("POST", "/api/v1/repos", Some(&w.alice), Some(&other));
    assert_eq!(r.status, 201, "{}", r.body);
    let status = |token: Option<&str>, repo: &str, run: i32, job: &str| {
        let path = format!("/api/v1/repos/alice/{repo}/runs/{run}/jobs/{job}/log.txt");
        let r = w.s.client().api("GET", &path, token, None);
        assert!(r.status == 200 || !r.body.contains("a line"));
        r.status
    };
    let dave = crate::work_orders::token(&w.s, "dave", &["repo:write"]);
    assert_eq!(status(Some(&w.carol), "demo", 1, "a"), 200);
    assert_eq!(status(Some(&dave), "demo", 1, "a"), 404);
    assert_eq!(status(None, "demo", 1, "a"), 404);
    // A job is only found in its own run and repository.
    for (repo, run, job) in [
        ("demo", 2, "a"),
        ("other", 1, "a"),
        ("demo", 1, "b"),
        ("demo", 1, "a.1"),
        ("demo", 1, "a.2"),
        ("demo", 1, "..%2f..%2fa"),
    ] {
        assert_eq!(
            status(Some(&w.alice), repo, run, job),
            404,
            "{repo} {run} {job}"
        );
    }
}

#[test]
fn conf_ci_04_old_runs_go_with_their_logs() {
    let mut w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let dir = tmp.path().join("work");
    let rows = json!([{"at_ms": 1, "step": 0, "text": "a line"}]);
    let end = json!({"result": "success", "message": null});
    for _ in 0..3 {
        let workflow = format!("{WORKFLOW}# {}\n", uuid::Uuid::now_v7());
        push(&w, &git, &dir, &workflow);
        let task = next(&w.s, &runner);
        report(
            &w.s,
            &runner,
            &task,
            &json!({"from": 0, "rows": rows, "end": end}),
        );
    }
    settled(&w.s);
    let commit =
        w.s.db
            .query_one("SELECT commit_oid FROM workflow_runs WHERE number = 1");
    // One ended long ago, one is as old but was never approved, one is new.
    w.s.db.execute(
        "UPDATE workflow_runs SET created_at = now() - interval '100 days',
             finished_at = now() - interval '91 days' WHERE number = 1",
    );
    w.s.db.execute(
        "UPDATE workflow_runs SET created_at = now() - interval '91 days',
             state = 'awaiting_approval', trust = 'external', finished_at = NULL WHERE number = 2",
    );
    let repo = w.s.repo_path(&DEMO);
    let logs = w.s.data_dir().join("ci/logs");
    let left = |w: &World| {
        let runs = "SELECT coalesce(string_agg(number::text, ' ' ORDER BY number), '') \
                    FROM workflow_runs";
        let pins = git.ok(&repo, &["for-each-ref", "refs/slath/ci/"]);
        let logs = std::fs::read_dir(&logs).unwrap().count();
        (w.s.db.query_one(runs), pins.lines().count(), logs)
    };
    assert_eq!(left(&w), ("1 2 3".to_owned(), 3, 3));
    // As if its repository had been deleted.
    std::fs::create_dir(logs.join(uuid::Uuid::now_v7().to_string())).unwrap();
    w.s.stop();
    // It cleans up at the start and then each hour.
    w.s.start_again(&slath_bin()).unwrap();
    let expected = ("3".to_owned(), 1, 1);
    eventually(&w.s, "old runs are removed", || left(&w) == expected);
    let read = |run: i32| w.api(&w.carol, "GET", &format!("/runs/{run}"), None).status;
    assert_eq!((read(1), read(3)), (404, 200));
    // What it reported stays with the commit.
    let statuses = w.api(
        &w.carol,
        "GET",
        &format!("/commits/{commit}/statuses"),
        None,
    );
    assert!(statuses.body.contains("\"success\""), "{}", statuses.body);
}
