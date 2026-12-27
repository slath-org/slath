// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs that have to fail without the change of a merge request run a second
//! time on the code before it, with only the change's tests.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_mr_runs::{MR, open, open_from_fork};
use crate::ci_reports::report;
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{name, next, register};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n\
    ci_changed_tests = 2\n";

const WORKFLOW: &str = "\
name: Tests
on: {pull_request: }
concurrency: {group: \"${{ github.ref }}\", cancel-in-progress: true}
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  unit:
    needs: build
    runs-on: linux
    fails-without-change: true
    steps:
      - uses: actions/checkout@v7
      - run: x
        env: {TESTS: \"${{ join(slath.changed_tests, ' ') }}\"}
  lint: {runs-on: linux, steps: [{run: x}]}
";

const CHECK: &str = "ci/Tests/unit without the change";

struct Repo {
    w: World,
    git: GitClient,
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    runner: String,
}

impl Repo {
    /// `main` has a workflow, code, and a test.
    fn new(workflow: &str) -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        clone(&w, &git, &dir);
        let files = [
            (".slath/workflows/tests.yml", workflow),
            ("src/code", "wrong"),
            ("tests/old", "old"),
        ];
        commit(&git, &dir, &files);
        git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
        git.ok(&dir, &["switch", "-qc", "topic"]);
        let runner = register(&w, &json!({}));
        Self {
            w,
            git,
            _tmp: tmp,
            dir,
            runner,
        }
    }

    /// Pushes to the branch of the merge request, and returns the head.
    fn push(&self, files: &[(&str, &str)]) -> String {
        commit(&self.git, &self.dir, files);
        self.git.ok(&self.dir, &["push", "-qf", "origin", "topic"]);
        settled(&self.w.s);
        self.git
            .ok(&self.dir, &["rev-parse", "HEAD"])
            .trim()
            .to_owned()
    }

    fn open(&self) {
        let body = json!({"title": "Fix it", "source_branch": "topic"});
        open(&self.w, &self.w.bob, body);
        settled(&self.w.s);
    }

    /// Works on the next job, which has to have this name.
    fn work(&self, expected: &str, how: How) -> Value {
        let task = next(&self.w.s, &self.runner);
        assert_eq!(name(&task), expected);
        self.finish(&task, how);
        task
    }

    fn finish(&self, task: &Value, how: How) {
        let step = |number, outcome: &str, exit_code: Option<i32>| {
            let mut state = json!({"started_ms": 1, "took_ms": 5, "outcome": outcome});
            if let Some(code) = exit_code {
                state["exit_code"] = json!(code);
            }
            json!({"step": number, "state": {"finished": state}})
        };
        // The only one, or the one after the checkout.
        let script = i32::from(name(task) == "unit");
        let (steps, result) = match how {
            How::Passes => (json!([]), "success"),
            How::Fails => (json!([step(script, "failure", Some(101))]), "failure"),
            How::HasNoCode => (json!([step(0, "failure", None)]), "failure"),
        };
        let end = json!({"result": result, "message": null});
        let end = json!({"from": 0, "steps": steps, "end": end});
        report(&self.w.s, &self.runner, task, &end);
        settled(&self.w.s);
    }

    /// The run with the change, in which all jobs but `unit` pass.
    fn with_change(&self, unit: How) {
        for (job, how) in [
            ("build", How::Passes),
            ("lint", How::Passes),
            ("unit", unit),
        ] {
            self.work(job, how);
        }
    }

    /// The state of the check of `unit`, what it says, and its run's number.
    fn check(&self, head: &str) -> (String, String, i64) {
        let path = format!("/commits/{head}/statuses");
        let statuses = self.w.api(&self.w.bob, "GET", &path, None).json();
        let mut statuses = statuses.as_array().unwrap().iter();
        let found = statuses.find(|s| s["context"] == CHECK);
        let found = found.unwrap_or_else(|| panic!("no check on {head}"));
        let text = |field: &str| found[field].as_str().unwrap().to_owned();
        (
            text("state"),
            text("description"),
            found["run"]["number"].as_i64().unwrap(),
        )
    }

    fn is(&self, head: &str, (state, words, run): (&str, &str, i64)) {
        let expected = (state.to_owned(), words.to_owned(), run);
        assert_eq!(self.check(head), expected);
    }

    fn has_no_job(&self) {
        assert!(next(&self.w.s, &self.runner).is_null());
    }
}

#[derive(Clone, Copy)]
enum How {
    Passes,
    /// Its script fails.
    Fails,
    /// Its checkout fails, before any script.
    HasNoCode,
}

const WAITS: &str = "Waits for the tests with the change";
const RUNS: &str = "Tests run without the change";
const GOOD: &str = "They fail without the change and pass with it";

#[test]
fn conf_ci_14_a_fix_shows_that_its_tests_need_it() {
    let r = Repo::new(WORKFLOW);
    let head = r.push(&[
        ("src/code", "right"),
        ("tests/new", "new"),
        ("tests/old", "more"),
    ]);
    r.open();
    let facts = r.w.api(&r.w.bob, "GET", &format!("{MR}/facts"), None);
    let facts = facts.json();
    assert_eq!(facts["changed_tests"], json!(["tests/new", "tests/old"]));
    // It has no status before its turn, as any job.
    r.work("build", How::Passes);
    r.is(&head, ("pending", WAITS, 1));
    let lint = r.work("lint", How::Passes);
    assert_eq!(lint["contexts"]["slath"]["without_change"], json!(false));
    let with = r.work("unit", How::Passes);
    let slath = &with["contexts"]["slath"];
    assert_eq!(slath["changed_tests"], json!(["tests/new", "tests/old"]));
    assert_eq!(slath["sha"], json!(head));
    r.is(&head, ("pending", RUNS, 2));

    // Only what it needs runs with it, on the code before the change.
    r.work("build", How::Passes);
    let without = next(&r.w.s, &r.runner);
    let slath = &without["contexts"]["slath"];
    assert_eq!(slath["without_change"], json!(true));
    assert_eq!(slath["changed_tests"], json!(["tests/new", "tests/old"]));
    let hidden = without["contexts"]["github"]["sha"].as_str().unwrap();
    assert_ne!(hidden, head);
    // No ref leads to it.
    let of = |token: &str| http_url(&r.w.s, token, "alice/demo");
    let refs = r.git.ok(&r.dir, &["ls-remote", &of(&r.w.carol)]);
    assert!(refs.contains(&head) && !refs.contains(hidden), "{refs}");
    let all = ["fetch", "-q", "origin", "+refs/*:refs/all/*"];
    r.git.ok(&r.dir, &all);
    r.git.fails(&r.dir, &["cat-file", "-e", hidden]);
    // The job fetches it by its ID.
    let token = without["token"].as_str().unwrap();
    r.git.ok(&r.dir, &["fetch", "-q", &of(token), hidden]);
    for (file, text) in [
        ("src/code", "wrong"),
        ("tests/new", "new"),
        ("tests/old", "more"),
    ] {
        assert_eq!(
            r.git.ok(&r.dir, &["show", &format!("{hidden}:{file}")]),
            text
        );
    }
    r.finish(&without, How::Fails);
    r.has_no_job();
    r.is(&head, ("success", GOOD, 2));
    // Each of the two runs leads to the other one.
    let run = |number: i32| {
        let path = format!("/runs/{number}");
        r.w.api(&r.w.bob, "GET", &path, None).json()
    };
    let of = |run: &Value| {
        ["without_change", "with_change_run", "without_change_run"].map(|key| run[key].clone())
    };
    assert_eq!(of(&run(1)), [json!(false), Value::Null, json!(2)]);
    assert_eq!(of(&run(2)), [json!(true), json!(1), Value::Null]);

    // Its own commit has no checks, and nobody hears of any.
    let count = |commit: &str| {
        let query =
            format!("SELECT count(*)::text FROM commit_statuses WHERE commit_oid = '{commit}'");
        r.w.s.db.query_one(&query)
    };
    assert_eq!(count(hidden), "0");
    let before = count(&head);

    // The job runs again with the change. That changes neither the tests nor
    // the code before it, so the answer stays.
    let again = r.w.api(
        &r.w.bob,
        "POST",
        "/runs/1/rerun",
        Some(json!({"jobs": "all"})),
    );
    assert!(again.status < 300, "{}", again.body);
    settled(&r.w.s);
    r.with_change(How::Passes);
    r.has_no_job();
    r.is(&head, ("success", GOOD, 2));
    assert_ne!(count(&head), before, "the jobs' own checks are new");
}

#[test]
fn conf_ci_14_only_a_real_answer_counts() {
    let r = Repo::new(WORKFLOW);
    let no = |words| ("failure", words, 2);
    // They pass without the change.
    let head = r.push(&[("src/code", "right"), ("tests/new", "new")]);
    r.open();
    r.with_change(How::Passes);
    r.work("build", How::Passes);
    r.work("unit", How::Passes);
    r.is(&head, no("They pass without the change, too"));

    // They fail with it, so there's nothing to run without it.
    let head = r.push(&[("tests/new", "newer")]);
    r.with_change(How::Fails);
    r.is(&head, ("failure", "They fail with the change", 3));
    r.has_no_job();
    // Once they pass, there is.
    let again = r.w.api(
        &r.w.bob,
        "POST",
        "/runs/3/rerun",
        Some(json!({"jobs": "failed"})),
    );
    assert!(again.status < 300, "{}", again.body);
    settled(&r.w.s);
    r.is(&head, ("pending", WAITS, 3));
    r.work("unit", How::Passes);
    r.is(&head, ("pending", RUNS, 4));
    r.work("build", How::Passes);
    // The checkout says nothing about the tests.
    r.work("unit", How::HasNoCode);
    r.is(&head, ("error", "Ended without running the tests", 4));
    // The run without the change can run again by itself.
    let again = r.w.api(
        &r.w.bob,
        "POST",
        "/runs/4/rerun",
        Some(json!({"jobs": "failed"})),
    );
    assert!(again.status < 300, "{}", again.body);
    settled(&r.w.s);
    r.is(&head, ("pending", RUNS, 4));
    r.work("unit", How::Fails);
    r.is(&head, ("success", GOOD, 4));

    // A build that fails without the change keeps the tests from running.
    let head = r.push(&[("tests/new", "newest")]);
    r.with_change(How::Passes);
    r.work("build", How::Fails);
    r.is(&head, ("error", "The job didn't run without the change", 6));
}

#[test]
fn conf_ci_14_a_change_without_tests_says_so() {
    let r = Repo::new(WORKFLOW);
    let head = r.push(&[("src/code", "right")]);
    r.open();
    r.with_change(How::Passes);
    r.is(&head, ("skipped", "No tests were added or changed", 1));
    r.has_no_job();

    // With many, a job can't read their names, but runs without the change.
    let files = [("tests/1", "x"), ("tests/2", "x"), ("tests/3", "x")];
    let head = r.push(&files);
    r.work("build", How::Passes);
    r.work("lint", How::Passes);
    let task = r.work("unit", How::Passes);
    assert_eq!(task["contexts"]["slath"]["changed_tests"], json!([]));
    r.is(&head, ("pending", RUNS, 3));
}

#[test]
fn conf_ci_14_a_new_revision_does_not_wait_for_the_old_ones_answer() {
    let r = Repo::new(WORKFLOW);
    let old = r.push(&[("tests/new", "new")]);
    r.open();
    r.with_change(How::Passes);
    r.is(&old, ("pending", RUNS, 2));
    // The run of the next revision has the group of the one with the change.
    let head = r.push(&[("tests/new", "newer")]);
    r.work("build", How::Passes);
    // Both go on.
    let states = r.w.s.db.query_one(
        "SELECT string_agg(concat_ws(' ', number, state), ', ' ORDER BY number) FROM workflow_runs",
    );
    assert_eq!(states, "1 success, 2 running, 3 running");
    for _ in 0..4 {
        let task = next(&r.w.s, &r.runner);
        let end = json!({"from": 0, "end": {"result": "success", "message": null}});
        report(&r.w.s, &r.runner, &task, &end);
        settled(&r.w.s);
    }
    // The newer answer takes the place of the older one if that still runs.
    assert_eq!(r.check(&head).2, 4);
}

#[test]
fn conf_ci_14_code_from_outside_runs_once_it_is_approved() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let (_, of_dave) = open_from_fork(&w, &git, &dir, WORKFLOW);
    commit(&git, &dir, &[("tests/new", "new")]);
    git.ok(&dir, &["push", "-q", &of_dave, "topic"]);
    settled(&w.s);
    let runner = register(&w, &json!({}));
    w.s.db.execute("UPDATE runners SET accepts_external = true");
    assert!(next(&w.s, &runner).is_null());
    let r = w.api(&w.alice, "POST", "/runs/2/approve", None);
    assert!(r.status < 300, "{}", r.body);
    settled(&w.s);
    let runs = || {
        let what = "concat_ws(' ', number, state, approved_by IS NOT NULL)";
        let query = format!("SELECT string_agg({what}, ', ' ORDER BY number) FROM workflow_runs");
        w.s.db.query_one(&query)
    };
    for expected in ["build", "lint", "unit", "build"] {
        let task = next(&w.s, &runner);
        assert_eq!(
            (name(&task), &task["trust"]),
            (expected, &json!("external")),
            "{}",
            runs()
        );
        let end = json!({"from": 0, "end": {"result": "success", "message": null}});
        report(&w.s, &runner, &task, &end);
        settled(&w.s);
    }
    // The approval was for the same code.
    assert_eq!(runs(), "1 cancelled f, 2 success t, 3 running t");
}

#[test]
fn conf_ci_14_a_branch_can_require_the_answer_and_the_queue_takes_it_from_the_head() {
    let workflow = WORKFLOW.replace("{pull_request: }", "[pull_request, merge_group]");
    let r = Repo::new(&workflow);
    let rule = json!({"pattern": "main", "required_status_contexts": [CHECK],
        "status_skipped_ok": [CHECK], "required_approvals": 0, "merge_queue_minutes": 60});
    let made = r.w.api(&r.w.alice, "POST", "/protections", Some(rule));
    assert!(made.status < 300, "{}", made.body);
    r.push(&[("src/code", "right"), ("tests/new", "new")]);
    r.open();
    let is = |state: &str, words: &str| {
        let path = format!("{MR}/mergeability");
        let box_ = r.w.api(&r.w.alice, "GET", &path, None).json();
        let mut all = box_["requirements"].as_array().unwrap().iter();
        let found = all.find(|one| one["reason"].as_str().unwrap().starts_with(CHECK));
        let found = found.unwrap_or_else(|| panic!("{box_}"));
        assert_eq!(found["state"], state, "{found}");
        let reason = found["reason"].as_str().unwrap();
        assert!(reason.contains(words), "{reason}");
    };
    let add = || {
        let head = r.w.api(&r.w.alice, "GET", MR, None).json()["head_oid"].clone();
        let body = json!({"strategy": "merge-commit", "expected_head_oid": head});
        let path = format!("{MR}/queue");
        let status = r.w.api(&r.w.alice, "POST", &path, Some(body)).status;
        settled(&r.w.s);
        status
    };
    // Nothing is known yet, and then the answer is no.
    is("pending", "no status yet");
    r.with_change(How::Passes);
    is("pending", "pending");
    r.work("build", How::Passes);
    r.work("unit", How::Passes);
    is("unmet", "failure");
    assert!(add() >= 400);

    // Without tests there's nothing to show, which the rule allows.
    let main = r.git.ok(&r.dir, &["rev-parse", "origin/main"]);
    r.git.ok(&r.dir, &["reset", "-q", "--hard", main.trim()]);
    r.push(&[("src/code", "right")]);
    r.with_change(How::Passes);
    is("met", "skipped");

    // The commit that the queue tests has no such answer of its own. That of
    // the merge request's head counts, so it lands.
    r.push(&[("tests/new", "newer")]);
    r.with_change(How::Passes);
    r.work("build", How::Passes);
    r.work("unit", How::Fails);
    is("met", "success");
    assert_eq!(add(), 200);
    r.git.ok(&r.dir, &["fetch", "-q", "origin", "main"]);
    let parents = ["rev-list", "--parents", "-n1", "FETCH_HEAD"];
    let parents = r.git.ok(&r.dir, &parents);
    let expected = r.git.ok(&r.dir, &["rev-parse", "HEAD"]);
    assert_eq!(parents.split_whitespace().nth(2), Some(expected.trim()));
}
