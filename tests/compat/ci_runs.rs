// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs that a push starts: which workflows, for whom, and what their
//! jobs become. No runner takes the jobs here.

use std::path::Path;

use serde_json::json;
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

use crate::fork_merge_requests::{eventually, http_url};
use crate::work_orders::World;

pub(crate) const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_refs_per_push = 3\n";

const TESTS: &str = "\
name: Tests
on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    needs: build
    strategy: {matrix: {v: [1, 2]}}
    runs-on: linux
    steps: [{run: 'make test'}]
  nightly: {if: github.event_name == 'schedule', runs-on: linux, steps: [{run: x}]}
  after: {needs: nightly, runs-on: linux, steps: [{run: x}]}
";

const DOCS: &str = "\
on: {push: {paths: ['docs/**']}}
jobs: {docs: {runs-on: linux, steps: [{run: 'make docs'}]}}
";

/// All runs, one per line: number, file, ref, trust, and state.
fn runs(s: &TestServer) -> String {
    s.db.query_one(
        "SELECT coalesce(string_agg(concat_ws(' ', number, workflow_path, convert_from(ref, 'UTF8'),
             trust, state), E'\\n' ORDER BY number), '') FROM workflow_runs",
    )
    .replace(".slath/workflows/", "")
    .replace("refs/", "")
}

/// Waits until everything that pushes have set off is done.
pub(crate) fn settled(s: &TestServer) -> String {
    eventually(s, "jobs are still open", || {
        s.db.query_one("SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running')") == "0"
    });
    runs(s)
}

pub(crate) fn commit(git: &GitClient, dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git.ok(dir, &["add", "."]);
    git.ok(dir, &["commit", "-qm", "change"]);
}

/// A clone of the demo repository that pushes as the owner of a token.
pub(crate) fn clone(w: &World, git: &GitClient, dir: &Path) {
    let url = http_url(&w.s, &w.alice, "alice/demo");
    git.ok(dir.parent().unwrap(), &["clone", "-q", &url, "work"]);
}

#[test]
fn conf_ci_01_a_push_starts_runs_and_queues_what_can_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    // Pushes, and lists the files and refs of the runs that this starts.
    let mut known = 0;
    let mut push = |refs: &[&str]| {
        git.ok(&dir, &[&["push", "-q", "origin"], refs].concat());
        let all = settled(&w.s);
        let new: Vec<&str> = all.lines().skip(known).collect();
        known += new.len();
        let mut new: Vec<String> = new
            .iter()
            .map(|run| run.split(' ').skip(1).take(2).collect::<Vec<_>>().join(" "))
            .collect();
        new.sort_unstable();
        new
    };
    commit(
        &git,
        &dir,
        &[
            (".slath/workflows/docs.yml", DOCS),
            (".slath/workflows/tests.yml", TESTS),
            // Read only if the repository wants it.
            (".github/workflows/release.yml", TESTS),
        ],
    );
    // The first branch has nothing that tells what's new.
    let both = |name: &str| [format!("docs.yml {name}"), format!("tests.yml {name}")];
    assert_eq!(push(&["HEAD:main"]), both("heads/main"));
    let commit_of = |rev: &str| git.ok(&dir, &["rev-parse", rev]).trim().to_owned();
    let of_tests = "FROM workflow_runs r JOIN workflow_jobs j ON j.run_id = r.id
         LEFT JOIN ci_jobs c ON c.run_id = r.id AND c.key = j.key WHERE r.workflow_name = 'Tests'";
    let jobs = w.s.db.query_one(&format!(
        "SELECT string_agg(concat_ws(' ', j.key, j.outcome, c.context, c.state, c.labels,
             c.timeout_minutes), ', ' ORDER BY j.position) {of_tests}"
    ));
    assert_eq!(
        jobs,
        "build ci/Tests/build queued {linux} 360, test, nightly skipped, after skipped"
    );
    let github = w.s.db.query_one(&format!(
        "SELECT DISTINCT concat_ws(' ', contexts->'github'->>'actor', contexts->'github'->>'sha')
         {of_tests}"
    ));
    assert_eq!(github, format!("alice {}", commit_of("HEAD")));

    // Agents push new branches all the time: what counts is what they
    // change compared with the default branch.
    commit(&git, &dir, &[("src/a.c", "a")]);
    assert_eq!(push(&["HEAD:topic"]), ["tests.yml heads/topic"]);
    commit(&git, &dir, &[("docs/a.md", "a")]);
    assert_eq!(push(&["HEAD:topic"]), both("heads/topic"));
    commit(&git, &dir, &[("src/a.c", "b")]);
    assert_eq!(push(&["HEAD:topic"]), ["tests.yml heads/topic"]);
    assert_eq!(push(&["HEAD:other"]), both("heads/other"));

    // A tag that points to a tag runs its commit. Deleting starts nothing.
    git.ok(&dir, &["tag", "-am", "one", "v1"]);
    git.ok(&dir, &["tag", "-am", "two", "v2", "v1"]);
    assert_eq!(push(&["v2", ":topic"]), both("tags/v2"));
    let commits = w.s.db.query_one(
        "SELECT string_agg(DISTINCT commit_oid, ' ') FROM workflow_runs WHERE ref = 'refs/tags/v2'",
    );
    assert_eq!(commits, commit_of("HEAD"));

    // The commit of a run stays, also if its branch is gone.
    let pinned = w.s.db.query_one(
        "SELECT string_agg('refs/slath/ci/' || id || ' ' || commit_oid, E'\\n') FROM workflow_runs",
    );
    let bare = w.s.repo_path(&DEMO);
    for pin in pinned.lines() {
        let (name, commit) = pin.split_once(' ').unwrap();
        assert_eq!(
            git.ok(&bare, &["rev-parse", "--verify", name]).trim(),
            commit
        );
    }

    // A push of many branches, like that of a mirror, starts no flood.
    let many: Vec<String> = (0..5).map(|n| format!("HEAD:b{n}")).collect();
    let mut many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(push(&many).is_empty());
    many.push("HEAD:main");
    git.ok(&dir, &["commit", "-q", "--amend", "-m", "again"]);
    many.insert(0, "-f");
    assert_eq!(push(&many), both("heads/main"));
}

#[test]
fn conf_ci_08_only_people_who_may_write_are_trusted() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    let push = |token: &str, branch: &str| {
        let url = http_url(&w.s, token, "alice/demo");
        git.ok(&dir, &["push", "-q", &url, &format!("HEAD:{branch}")]);
        settled(&w.s).lines().last().unwrap().to_owned()
    };
    assert_eq!(push(&w.bob, "bob"), "1 tests.yml heads/bob trusted running");
    // Nothing of a bot's push is planned until a person agrees.
    let bot = push(&w.agent, "agent");
    assert_eq!(bot, "2 tests.yml heads/agent external awaiting_approval");
    let jobs = "SELECT count(*)::text FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
                WHERE r.number = 2";
    assert_eq!(w.s.db.query_one(jobs), "0");
    w.s.db
        .execute("UPDATE repositories SET trust_bot_runs = 'always'");
    let bot = push(&w.agent, "agent-2");
    assert_eq!(bot, "3 tests.yml heads/agent-2 trusted running");
}

#[test]
fn conf_ci_05_a_broken_workflow_is_a_run_that_says_so() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let broken = "on: push\njobs: {a: {runs-on: x, steps: [{uses: 'docker://a'}]}}\n";
    commit(&git, &dir, &[(".slath/workflows/a.yml", broken)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(settled(&w.s), "1 a.yml heads/main trusted error");
    let error = w.s.db.query_one("SELECT error FROM workflow_runs");
    assert!(error.starts_with("Line 2: "), "{error}");
    let reports = |commit: &str| {
        w.s.db.query_one(&format!(
            "SELECT coalesce(string_agg(concat_ws(' ', context, state, description), E'\\n'
                 ORDER BY context), '') FROM commit_statuses WHERE commit_oid = '{commit}'"
        ))
    };
    let head = || git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let error = error.replace('\n', "; ");
    assert_eq!(reports(&head()), format!("ci/a.yml error {error}"));

    // Settings that can't be computed: one job fails alone, under the name
    // that a branch rule would require, or the group of the whole run.
    let job = "on: push\njobs:\n  a: {runs-on: '${{ vars.NONE }}', steps: [{run: x}]}\n  \
               b: {runs-on: linux, steps: [{run: x}]}\n";
    let group = "on: push\nconcurrency: '${{ vars.NONE }}'\n\
                 jobs: {c: {runs-on: linux, steps: [{run: x}]}}\n";
    let files = [
        (".slath/workflows/a.yml", job),
        (".slath/workflows/b.yml", group),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let runs = settled(&w.s);
    let runs: Vec<&str> = runs.lines().skip(1).collect();
    let expected = [
        "2 a.yml heads/main trusted running",
        "3 b.yml heads/main trusted error",
    ];
    assert_eq!(runs, expected);
    assert_eq!(
        reports(&head()),
        "ci/a.yml/a error `runs-on`: a label is empty\n\
         ci/a.yml/b pending\n\
         ci/b.yml error `concurrency`: the group is empty"
    );
}

/// Off by default: nothing is read or stored.
#[test]
fn without_ci_a_push_starts_nothing() {
    let w = World::start();
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(settled(&w.s), "");
}

/// Ends the open jobs of a run as their runners would.
pub(crate) fn end_jobs(s: &TestServer, run: u32, state: &str, outputs: &str) {
    s.db.execute(&format!(
        "UPDATE ci_jobs SET state = '{state}', outputs = '{outputs}', finished_at = now()
         WHERE finished_at IS NULL AND run_id = (SELECT id FROM workflow_runs WHERE number = {run})"
    ));
    go_on(s, run);
}

pub(crate) fn go_on(s: &TestServer, run: u32) {
    s.db.execute(&format!(
        "INSERT INTO jobs (queue, kind, payload)
         SELECT 'default', 'workflow.continue', jsonb_build_object('run_id', id)
         FROM workflow_runs WHERE number = {run}"
    ));
    s.db.execute("SELECT pg_notify('slath_jobs', 'default')");
}

const STAGES: &str = "\
on: push
jobs:
  build: {runs-on: linux, outputs: {parts: x}, steps: [{run: make}]}
  test:
    needs: build
    strategy: {matrix: {part: '${{ fromJSON(needs.build.outputs.parts) }}'}}
    runs-on: linux
    steps: [{run: 'make test'}]
  deploy: {needs: test, runs-on: linux, steps: [{run: 'make deploy'}]}
  report: {needs: [test, deploy], if: always(), runs-on: linux, steps: [{run: 'make report'}]}
";

#[test]
fn conf_ci_01_a_run_goes_on_when_its_jobs_end() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", STAGES)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let jobs = || {
        settled(&w.s);
        w.s.db.query_one(
            "SELECT string_agg(c.name || ' ' || c.state, ', ' ORDER BY j.position, c.position)
             FROM ci_jobs c JOIN workflow_jobs j ON j.run_id = c.run_id AND j.key = c.key",
        )
    };
    assert_eq!(jobs(), "build queued");

    // The matrix comes from what the first job found out.
    end_jobs(&w.s, 1, "success", r#"{"parts": "[\"a\", \"b\"]"}"#);
    assert_eq!(jobs(), "build success, test (a) queued, test (b) queued");

    // As long as one of them runs, nothing else starts, however often the
    // server looks.
    w.s.db.execute(
        "UPDATE ci_jobs SET state = 'success', finished_at = now() WHERE name = 'test (a)'",
    );
    go_on(&w.s, 1);
    assert_eq!(jobs(), "build success, test (a) success, test (b) queued");

    // One failed, so there's no deployment, but a report.
    end_jobs(&w.s, 1, "failure", "{}");
    let failed = "build success, test (a) success, test (b) failure, report queued";
    assert_eq!(jobs(), failed);
    go_on(&w.s, 1);
    assert_eq!(jobs(), failed);
    end_jobs(&w.s, 1, "success", "{}");
    assert_eq!(settled(&w.s), "1 ci.yml heads/main trusted failure");
    let outcomes = w.s.db.query_one(
        "SELECT string_agg(key || ' ' || outcome, ', ' ORDER BY position) FROM workflow_jobs",
    );
    let expected = "build success, test failure, deploy skipped, report success";
    assert_eq!(outcomes, expected);
}

const MATRICES: &str = "\
name: M
on: push
jobs:
  fast: {runs-on: x, strategy: {matrix: {n: [1, 2, 3]}}, steps: [{run: x}]}
  slow: {runs-on: x, strategy: {fail-fast: false, matrix: {n: [1, 2]}}, steps: [{run: x}]}
  may:
    runs-on: x
    strategy: {matrix: {n: [1, 2]}}
    continue-on-error: ${{ matrix.n == 1 }}
    steps: [{run: x}]
";

#[test]
fn conf_ci_01_a_failed_combination_stops_the_others_of_its_matrix() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/m.yml", MATRICES)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    let jobs = |key: &str| {
        go_on(&w.s, 1);
        settled(&w.s);
        w.s.db.query_one(&format!(
            "SELECT string_agg(state || CASE WHEN cancel_requested_at IS NULL THEN '' ELSE '!' END,
                 ' ' ORDER BY position) FROM ci_jobs WHERE key = '{key}'"
        ))
    };
    w.s.db.execute(
        "UPDATE ci_jobs SET state = 'running', started_at = now() WHERE name = 'fast (2)'",
    );
    assert_eq!(jobs("fast"), "queued running queued");
    w.s.db.execute(
        "UPDATE ci_jobs SET state = 'failure', finished_at = now()
         WHERE name IN ('fast (1)', 'slow (1)', 'may (1)')",
    );
    // A runner has the second one: it's told, and the job ends with it.
    assert_eq!(jobs("fast"), "failure running! cancelled!");
    assert_eq!(jobs("slow"), "failure queued");
    assert_eq!(jobs("may"), "failure queued");
    let outcomes = || {
        w.s.db.query_one(
            "SELECT string_agg(key || ' ' || coalesce(outcome, '-'), ', ' ORDER BY position)
             FROM workflow_jobs",
        )
    };
    assert_eq!(outcomes(), "fast -, slow -, may -");
    end_jobs(&w.s, 1, "success", "{}");
    settled(&w.s);
    assert_eq!(outcomes(), "fast failure, slow failure, may success");
}

#[test]
fn conf_ci_01_a_rule_asks_for_the_report_of_slath_itself() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let ok = |r: slath_tests::http::Resp| {
        assert!(r.status < 300, "{}", r.body);
        r.json()
    };
    let rule = |pattern: &str, reporter: &str| {
        let rule = json!({"pattern": pattern, "required_approvals": 0,
            "required_status_contexts": ["ci/Tests/build"],
            "status_reporters": {"ci/Tests/build": [reporter]}});
        ok(w.api(&w.alice, "POST", "/protections", Some(rule)))
    };
    let made = rule("main", "Slath");
    assert_eq!(
        made["status_reporters"],
        json!({"ci/Tests/build": ["slath"]})
    );
    let mut alice = w.s.login("alice", PASSWORD);
    let path = format!(
        "/alice/demo/settings/protections?edit={}",
        made["id"].as_str().unwrap()
    );
    let page = alice.get(&path).body;
    assert!(
        page.contains(">ci/Tests/build by slath</textarea>"),
        "{page}"
    );

    // Anyone who may report could say so, before a job has.
    commit(&git, &dir, &[("README", "b")]);
    let bob = http_url(&w.s, &w.bob, "alice/demo");
    git.ok(&dir, &["push", "-q", &bob, "HEAD:topic"]);
    let mr = json!({"title": "Tests", "source_branch": "topic", "target_branch": "main"});
    let mr = ok(w.api(&w.bob, "POST", "/merge-requests", Some(mr)));
    let check = || {
        settled(&w.s);
        let path = format!("/merge-requests/{}/mergeability", mr["number"]);
        let m = ok(w.api(&w.alice, "GET", &path, None));
        let all = m["requirements"].as_array().unwrap();
        let check = all.iter().find(|r| r["key"] == "statuses").unwrap();
        check["reason"].as_str().unwrap().to_owned()
    };
    let reporter = slath_tests::http::create_token(&mut alice, "reports", &["statuses:write"]);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let claimed = json!({"state": "success", "context": "ci/Tests/build"});
    ok(w.api(
        &reporter,
        "POST",
        &format!("/statuses/{head}"),
        Some(claimed),
    ));
    assert_eq!(
        check(),
        "ci/Tests/build: no status counts; the report by alice doesn't count: only the listed reporters count."
    );

    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    git.ok(&dir, &["push", "-q", &bob, "HEAD:topic"]);
    assert_eq!(check(), "ci/Tests/build: pending, reported by Slath.");
    end_jobs(&w.s, 1, "success", "{}");
    assert_eq!(check(), "ci/Tests/build: success, reported by Slath.");

    // Nobody is on the lists of both rules.
    rule("ma*", "alice");
    assert_eq!(
        check(),
        "ci/Tests/build: no status counts; the report by Slath doesn't count: only the listed reporters count."
    );
}

#[test]
fn conf_ci_01_each_job_reports_a_status_that_nobody_can_replace() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let ok = |r: slath_tests::http::Resp| {
        assert!(r.status < 300, "{}", r.body);
        r.json()
    };
    let rule = json!({"pattern": "main", "required_approvals": 0,
        "required_status_contexts": ["ci/Tests/build"]});
    ok(w.api(&w.alice, "POST", "/protections", Some(rule)));

    // bob's own push starts the run, and its result still counts for his
    // merge request: Slath saw it itself.
    commit(&git, &dir, &[(".slath/workflows/tests.yml", TESTS)]);
    let bob = http_url(&w.s, &w.bob, "alice/demo");
    git.ok(&dir, &["push", "-q", &bob, "HEAD:topic"]);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let mr = json!({"title": "Tests", "source_branch": "topic", "target_branch": "main"});
    ok(w.api(&w.bob, "POST", "/merge-requests", Some(mr)));
    let check = || {
        settled(&w.s);
        let path = "/merge-requests/2/mergeability";
        let m = ok(w.api(&w.alice, "GET", path, None));
        let all = m["requirements"].as_array().unwrap();
        let check = all.iter().find(|r| r["key"] == "statuses").unwrap();
        check["reason"].as_str().unwrap().to_owned()
    };
    assert_eq!(check(), "ci/Tests/build: pending, reported by Slath.");
    end_jobs(&w.s, 1, "success", "{}");
    let passed = "ci/Tests/build: success, reported by Slath.";
    assert_eq!(check(), passed);

    // Others can still report, but it changes nothing.
    let mut alice = w.s.login("alice", PASSWORD);
    let reporter = slath_tests::http::create_token(&mut alice, "reports", &["statuses:write"]);
    let report = format!("/statuses/{head}");
    for state in ["failure", "pending"] {
        let forged = json!({"state": state, "context": "ci/Tests/build"});
        ok(w.api(&reporter, "POST", &report, Some(forged)));
        assert_eq!(check(), passed);
    }
    w.s.db.execute(
        "UPDATE ci_jobs SET state = 'cancelled', finished_at = now() WHERE name = 'test (1)'",
    );
    end_jobs(&w.s, 1, "failure", "{}");
    go_on(&w.s, 1);
    settled(&w.s);
    let statuses = format!("/commits/{head}/statuses");
    let shown = ok(w.api(&w.alice, "GET", &statuses, None));
    let shown = shown.as_array().unwrap().iter();
    let mut shown: Vec<String> = shown
        .map(|s| {
            assert_eq!(
                (&s["evidence"], &s["reporter"]),
                (&json!("observed"), &json!(null))
            );
            let text = |key: &str| s[key].as_str().unwrap_or("-").to_owned();
            [text("context"), text("state"), text("description")].join(" ")
        })
        .collect();
    shown.sort_unstable();
    let expected = [
        "ci/Tests/after skipped A job that it needs was skipped",
        "ci/Tests/build success -",
        "ci/Tests/nightly skipped Its `if` doesn't hold",
        "ci/Tests/test 1 error Cancelled",
        "ci/Tests/test 2 failure -",
    ];
    assert_eq!(shown, expected);
    // Each change once: two states of three jobs, and two that never ran.
    let count = "SELECT count(*)::text FROM commit_statuses WHERE creator_kind = 'ci'";
    assert_eq!(w.s.db.query_one(count), "8");

    let page = alice.get("/alice/demo/merge-requests/2");
    assert!(page.body.contains("<bdi>Slath</bdi>"), "{}", page.body);
}

const DEPLOY: &str = "\
on: push
concurrency:
  group: Deploy
  cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}
jobs: {deploy: {runs-on: linux, steps: [{run: 'make deploy'}]}}
";

#[test]
fn conf_ci_01_runs_of_a_group_never_overlap() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/deploy.yml", DEPLOY)]);
    let states = || {
        settled(&w.s);
        w.s.db
            .query_one("SELECT string_agg(state, ', ' ORDER BY number) FROM workflow_runs")
    };
    let push = |to: &str| {
        git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", "again"]);
        git.ok(&dir, &["push", "-q", "origin", &format!("HEAD:{to}")]);
        states()
    };

    // One runs and one waits: the newest.
    assert_eq!(push("main"), "running");
    assert_eq!(push("main"), "running, waiting");
    assert_eq!(push("main"), "running, cancelled, waiting");
    end_jobs(&w.s, 1, "success", "{}");
    assert_eq!(states(), "success, cancelled, running");

    // On other branches a newer one stops the one that runs. No runner has
    // its job yet, so that's immediate.
    let done = "success, cancelled, cancelled";
    assert_eq!(push("topic"), format!("{done}, running"));

    // If a runner has it, the newer one waits until it has really ended.
    let of_4 = "run_id = (SELECT id FROM workflow_runs WHERE number = 4)";
    w.s.db.execute(&format!(
        "UPDATE ci_jobs SET state = 'running' WHERE {of_4}"
    ));
    assert_eq!(push("topic"), format!("{done}, running, waiting"));
    go_on(&w.s, 5);
    assert_eq!(states(), format!("{done}, running, waiting"));
    end_jobs(&w.s, 4, "cancelled", "{}");
    let done = format!("{done}, cancelled");
    assert_eq!(states(), format!("{done}, running"));

    // A push that was earlier but is looked at later changes nothing.
    w.s.db.execute(
        "UPDATE workflow_runs SET triggered_at = now() + interval '1 hour' WHERE number = 5",
    );
    assert_eq!(push("topic"), format!("{done}, running, cancelled"));

    // No job of a run that never started was handed out.
    let handed_out = w.s.db.query_one(
        "SELECT string_agg(r.number::text, ' ' ORDER BY r.number)
         FROM ci_jobs c JOIN workflow_runs r ON r.id = c.run_id",
    );
    assert_eq!(handed_out, "1 3 4 5");
}

#[test]
fn conf_ci_01_runs_are_read_and_cancelled_through_the_api() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/ci.yml", STAGES)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main", "HEAD:topic"]);
    settled(&w.s);
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    let get = |path: &str| {
        let r = w.api(&w.carol, "GET", path, None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()
    };
    let numbers = |path: &str| -> Vec<i64> {
        let page = get(path);
        let items = page["items"].as_array().unwrap().iter();
        items.map(|run| run["number"].as_i64().unwrap()).collect()
    };
    assert_eq!(numbers("/runs"), [2, 1]);
    assert_eq!(
        numbers(&format!("/runs?commit={head}&state=running")),
        [2, 1]
    );
    assert_eq!(numbers("/runs?state=success"), [0; 0]);
    let of_topic = numbers("/runs?ref=topic");
    assert_eq!(numbers("/runs?ref=refs/heads/topic"), of_topic);
    assert_eq!(of_topic.len(), 1);
    for wrong in ["state=done", "commit=abc"] {
        let r = w.api(&w.carol, "GET", &format!("/runs?{wrong}"), None);
        assert_eq!(r.status, 422, "{}", r.body);
    }
    // The next page has the same filter.
    let r = w.api(&w.carol, "GET", "/runs?state=running&limit=1", None);
    let link = r.header("link").unwrap().to_owned();
    assert!(
        link.contains("/runs?state=running&limit=1&cursor="),
        "{link}"
    );

    let jobs = |run: &serde_json::Value| -> Vec<String> {
        let jobs = run["jobs"].as_array().unwrap().iter();
        jobs.map(|job| {
            let tasks = job["tasks"].as_array().unwrap().iter();
            let tasks = tasks.map(|t| format!("{}: {}", t["status_context"], t["state"]));
            let tasks: Vec<String> = tasks.collect();
            format!("{} {} [{}]", job["id"], job["state"], tasks.join(", ")).replace('"', "")
        })
        .collect()
    };
    let run = get("/runs/1");
    assert_eq!(
        (&run["commit_oid"], &run["actor"]),
        (&json!(head), &json!("alice"))
    );
    let expected = [
        "build queued [ci/ci.yml/build: queued]",
        "test blocked []",
        "deploy blocked []",
        "report blocked []",
    ];
    assert_eq!(jobs(&run), expected);

    // Only those who may write can stop it, and people who can't see the
    // repository learn nothing.
    let dave = crate::work_orders::token(&w.s, "dave", &["repo:write"]);
    for (who, path, status) in [
        (&w.carol, "/runs/1/cancel", 403),
        (&dave, "/runs/1/cancel", 404),
        (&w.bob, "/runs/3/cancel", 404),
    ] {
        assert_eq!(w.api(who, "POST", path, None).status, status, "{path}");
    }
    assert_eq!(w.api(&dave, "GET", "/runs/1", None).status, 404);
    assert_eq!(w.api(&dave, "GET", "/runs", None).status, 404);

    // No runner has the job, so the run goes on at once with what always
    // runs, and ends as cancelled.
    let cancel = |who: &str, run: u32| {
        let r = w.api(who, "POST", &format!("/runs/{run}/cancel"), None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()
    };
    assert_eq!(cancel(&w.bob, 1)["cancel_requested_by"], "bob");
    settled(&w.s);
    let expected = [
        "build cancelled [ci/ci.yml/build: cancelled]",
        "test cancelled []",
        "deploy cancelled []",
        "report queued [ci/ci.yml/report: queued]",
    ];
    assert_eq!(jobs(&get("/runs/1")), expected);
    end_jobs(&w.s, 1, "success", "{}");
    settled(&w.s);
    let done = get("/runs/1");
    assert_eq!(done["state"], "cancelled");
    // Again: nothing changes, also not who did it.
    assert_eq!(cancel(&w.alice, 1), done);
    // The other run isn't affected.
    assert_eq!(get("/runs/2")["state"], "running");
}

#[test]
fn conf_ci_01_a_cancelled_run_makes_room_in_its_group() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(".slath/workflows/deploy.yml", DEPLOY)]);
    for _ in 0..2 {
        git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", "again"]);
        git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
        settled(&w.s);
    }
    let states = || {
        settled(&w.s);
        w.s.db
            .query_one("SELECT string_agg(state, ', ' ORDER BY number) FROM workflow_runs")
    };
    let cancel = |run: u32| {
        let r = w.api(&w.bob, "POST", &format!("/runs/{run}/cancel"), None);
        assert_eq!(r.status, 200, "{}", r.body);
    };
    assert_eq!(states(), "running, waiting");
    cancel(1);
    assert_eq!(states(), "cancelled, running");
    git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", "again"]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(states(), "cancelled, running, waiting");
    // One that only waits ends at once, and the other goes on.
    cancel(3);
    assert_eq!(states(), "cancelled, running, cancelled");
}
