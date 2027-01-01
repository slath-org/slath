// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath-runner` with a real server. Jobs run on this machine, since not
//! every one has a container engine; `just test-runner` tests containers.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::server::{GitClient, TestServer, runner_bin};
use tempfile::TempDir;

use crate::ci_actions::publish;
use crate::ci_mr_runs::open;
use crate::ci_runners::{DEMO, registration};
use crate::ci_runs::{clone, commit};
use crate::ci_tasks::push;
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n";

/// A machine with a runner. Killed at the end.
pub(crate) struct Machine {
    directory: TempDir,
    process: Option<Child>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

impl Machine {
    /// Registers it for alice/demo.
    pub(crate) fn new(w: &World, jobs: u32, options: &[&str]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        // Behind a symbolic link, as `/var` and `/tmp` are on macOS.
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(directory.path(), &link).unwrap();
        let state = link.join("state");
        let config = format!("jobs = {jobs}\nstate_dir = {state:?}\n");
        std::fs::write(directory.path().join("config.toml"), config).unwrap();
        let machine = Self {
            directory,
            process: None,
        };
        let token = registration(&w.s, &w.alice, DEMO);
        let mut register = machine.command(&["register", &w.s.base(), "--host"]);
        register.args(["--name", "here"]).args(options);
        let output = register.env("SLATH_RUNNER_TOKEN", token).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{said}");
        machine
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(runner_bin());
        command
            .arg("--config")
            .arg(self.directory.path().join("config.toml"));
        command.args(arguments).env_remove("GITHUB_ACTIONS");
        command
    }

    pub(crate) fn start(&mut self) {
        let log = std::fs::File::create(self.directory.path().join("log")).unwrap();
        let mut run = self.command(&["run"]);
        self.process = Some(run.stderr(log).stdin(Stdio::null()).spawn().unwrap());
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.directory.path().join("log")).unwrap()
    }

    /// The directories of jobs.
    fn jobs(&self) -> usize {
        let jobs = std::fs::read_dir(self.directory.path().join("state/jobs"));
        jobs.map_or(0, Iterator::count)
    }

    fn signal(&self, name: &str) {
        let id = self.process.as_ref().unwrap().id().to_string();
        let sent = Command::new("kill").args(["-s", name, &id]).status();
        assert!(sent.unwrap().success());
    }

    /// Waits until it has ended by itself, and whether it went well.
    fn wait(&mut self) -> bool {
        let mut process = self.process.take().unwrap();
        let start = Instant::now();
        loop {
            if let Some(status) = process.try_wait().unwrap() {
                return status.success();
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until something is as it should be.
    pub(crate) fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(
                start.elapsed() < Duration::from_secs(40),
                "{what}\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The states of all jobs, in order.
pub(crate) fn states(s: &TestServer) -> String {
    s.db.query_one(
        "SELECT coalesce(string_agg(name || ' ' || state, ', ' ORDER BY id), '') FROM ci_jobs",
    )
}

/// Everything in the logs of all jobs.
pub(crate) fn logs(s: &TestServer) -> String {
    let mut all = String::new();
    for run in std::fs::read_dir(s.data_dir().join("ci/logs"))
        .into_iter()
        .flatten()
    {
        for file in std::fs::read_dir(run.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "log") {
                all += &std::fs::read_to_string(path).unwrap();
            }
        }
    }
    all
}

fn is_running(id: &str) -> bool {
    let stat = std::fs::read_to_string(Path::new("/proc").join(id).join("stat"));
    stat.is_ok_and(|stat| !stat.contains(") Z "))
}

const PIPELINE: &str = "\
on: push
env: {KEY: \"${{ secrets.KEY }}\"}
jobs:
  build:
    runs-on: [linux, self-hosted]
    outputs: {name: \"${{ steps.make.outputs.name }}\"}
    steps:
      - {id: make, run: \"echo name=thing-$GITHUB_RUN_NUMBER >> $GITHUB_OUTPUT; echo key $KEY\"}
      - run: test \"$(pwd -P)\" = \"$GITHUB_WORKSPACE\"
  test:
    needs: build
    runs-on: linux
    strategy: {matrix: {part: [1, 2]}}
    steps:
      - run: echo testing $NAME part $PART
        env: {NAME: \"${{ needs.build.outputs.name }}\", PART: \"${{ matrix.part }}\"}
      - run: exit $(($PART - 1))
        env: {PART: \"${{ matrix.part }}\"}
  report:
    needs: test
    if: always()
    runs-on: linux
    steps: [{run: \"echo result $R\", env: {R: \"${{ needs.test.result }}\"}}]
";

#[test]
fn conf_ci_02_a_runner_works_on_a_whole_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let body = json!({"value": "a long secret"});
    let path = "/api/v1/repos/alice/demo/ci/secrets/KEY";
    let r = w.s.client().api("PUT", path, Some(&w.alice), Some(&body));
    assert_eq!(r.status, 204, "{}", r.body);
    let mut machine = Machine::new(&w, 2, &[]);
    machine.start();
    let start = Instant::now();
    push(&w, &git, &tmp.path().join("work"), PIPELINE);
    let state = || {
        w.s.db
            .query_one("SELECT string_agg(state, ',') FROM workflow_runs")
    };
    machine.until("the run has ended", || state() == "failure");
    let took = start.elapsed();
    let all = states(&w.s);
    let expected = "build success, test (1) success, test (2) failure, report success";
    assert_eq!(all, expected, "{}", machine.log());
    let logs = logs(&w.s);
    for line in [
        "key ***",
        "testing thing-1 part 1",
        "testing thing-1 part 2",
        "##[error]The step ended with exit code 1.",
        "result failure",
    ] {
        assert!(logs.contains(line), "{line} isn't in\n{logs}");
    }
    assert!(!logs.contains("a long secret"));
    assert!(!machine.log().contains("a long secret"));
    // Four short jobs in three stages shouldn't wait for each other long.
    assert!(took < Duration::from_secs(20), "{took:?}");
    machine.until("nothing is left", || machine.jobs() == 0);
    let runners = w.s.client().api(
        "GET",
        "/api/v1/repos/alice/demo/ci/runners",
        Some(&w.alice),
        None,
    );
    let runner: Value = runners.json()[0].clone();
    assert_eq!(
        (&runner["name"], &runner["mode"]),
        (&json!("here"), &json!("host"))
    );
}

const SLOW: &str = "\
on: push
jobs:
  slow:
    runs-on: linux
    steps:
      - run: \"sleep 300 & echo $! > /tmp/NAME; echo $$ >> /tmp/NAME; wait\"
      - {if: always(), run: echo cleaned up}
";

/// A run with a step that takes long, and the IDs of its processes.
fn slow(w: &World, machine: &Machine, git: &GitClient, tmp: &Path) -> Vec<String> {
    let file = tmp.join("processes");
    push(
        w,
        git,
        &tmp.join("work"),
        &SLOW.replace("/tmp/NAME", file.to_str().unwrap()),
    );
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    machine.until("the step runs", || read().lines().count() == 2);
    read().lines().map(str::to_owned).collect()
}

#[test]
fn conf_ci_01_a_cancelled_job_ends_and_cleans_up() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &[]);
    machine.start();
    let processes = slow(&w, &machine, &git, tmp.path());
    let path = "/api/v1/repos/alice/demo/runs/1/cancel";
    let r = w.s.client().api("POST", path, Some(&w.alice), None);
    assert!(r.status < 300, "{} {}", r.status, r.body);
    machine.until("the job is cancelled", || states(&w.s) == "slow cancelled");
    machine.until("its steps clean up", || logs(&w.s).contains("cleaned up"));
    assert!(!processes.iter().any(|id| is_running(id)));
    machine.until("nothing is left", || machine.jobs() == 0);
}

#[test]
fn conf_ci_09_nothing_is_left_of_a_killed_runner() {
    let w = World::start_with("[ci]\nenabled = true\ntask_idle_timeout = \"3s\"\n");
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &[]);
    machine.start();
    let processes = slow(&w, &machine, &git, tmp.path());
    machine.signal("KILL");
    assert!(!machine.wait());
    machine.until("the job's processes end", || {
        !processes.iter().any(|id| is_running(id))
    });
    assert_eq!(machine.jobs(), 1);
    machine.start();
    machine.until("its directory is removed", || machine.jobs() == 0);
    // It had started, so it isn't repeated.
    machine.until("the server gives it up", || states(&w.s) == "slow error");
}

#[test]
fn conf_ci_02_a_runner_that_stops_says_so() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &[]);
    machine.start();
    let processes = slow(&w, &machine, &git, tmp.path());
    machine.signal("TERM");
    assert!(machine.wait(), "{}", machine.log());
    // Known at once, not only when the server gives up waiting.
    assert_eq!(states(&w.s), "slow error");
    let why = w.s.db.query_one("SELECT message FROM ci_jobs");
    assert!(why.contains("the runner was stopped"), "{why}");
    assert!(!processes.iter().any(|id| is_running(id)));
    assert_eq!(machine.jobs(), 0);

    // One that was removed ends by itself, and says why.
    let runners = "/api/v1/repos/alice/demo/ci/runners";
    let id = w.s.db.query_one("SELECT id::text FROM runners");
    let r =
        w.s.client()
            .api("DELETE", &format!("{runners}/{id}"), Some(&w.alice), None);
    assert_eq!(r.status, 204, "{}", r.body);
    machine.start();
    assert!(!machine.wait());
    let log = machine.log();
    assert!(
        log.contains("The runner’s credential isn’t valid, or it was removed."),
        "{log}"
    );
}

#[test]
fn a_runner_finds_out_whether_its_server_knows_it() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let machine = Machine::new(&w, 1, &[]);
    let workflow = "on: push\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";
    push(&w, &git, &tmp.path().join("work"), workflow);
    let finding = |code: &str| {
        let output = machine.command(&["doctor", "--output", "json"]).output();
        let all: Value = serde_json::from_slice(&output.unwrap().stdout).unwrap();
        let mut checks = all["checks"].as_array().unwrap().iter();
        let check = checks.find(|check| check["code"] == code);
        check.unwrap_or_else(|| panic!("{all:#}"))["status"].clone()
    };
    let seen = || w.s.db.query_one("SELECT last_seen_at::text FROM runners");
    let registered = seen();
    // At once, and without taking the job that waits.
    let start = Instant::now();
    assert_eq!(finding("server.reachable"), "ok");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(states(&w.s), "a queued");
    // It isn't running, so the server doesn't say that it is.
    assert_eq!(seen(), registered);

    let id = w.s.db.query_one("SELECT id::text FROM runners");
    let path = format!("/api/v1/repos/alice/demo/ci/runners/{id}");
    let r = w.s.client().api("DELETE", &path, Some(&w.alice), None);
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(finding("server.credential"), "fail");
}

#[test]
#[cfg(target_os = "linux")]
fn conf_sec_02_a_runner_knows_that_it_is_next_to_its_server() {
    // The server isn't told to be elsewhere, as it is in other tests.
    let w = World::start_env(CONFIG, &[("SLATH_TEST_MACHINE", "")]);
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config.toml");
    let state = tmp.path().join("state");
    std::fs::write(&config, format!("state_dir = {state:?}\n")).unwrap();
    let token = registration(&w.s, &w.alice, DEMO);
    let run = |arguments: &[&str]| {
        let mut command = Command::new(runner_bin());
        command.arg("--config").arg(&config).args(arguments);
        command.env("SLATH_RUNNER_TOKEN", &token).output().unwrap()
    };
    let output = run(&["register", &w.s.base(), "--host"]);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success() && said.contains("Leave out `--host`"),
        "{said}"
    );
    let output = run(&["register", &w.s.base()]);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{said}");
    // Here, the server runs as the same user.
    let found: Value =
        serde_json::from_slice(&run(&["doctor", "--output", "json"]).stdout).unwrap();
    let mut checks = found["checks"].as_array().unwrap().iter();
    let check = checks.find(|check| check["code"] == "server.apart");
    assert_eq!(
        check.unwrap_or_else(|| panic!("{found:#}"))["status"],
        "fail"
    );
}

#[test]
fn conf_ci_02_a_job_goes_on_while_the_server_is_away() {
    let mut w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &["--ephemeral"]);
    machine.start();
    let (go, on) = (tmp.path().join("go"), tmp.path().join("on"));
    let script = format!(
        "touch {}; until [ -e {} ]; do sleep 0.1; done; echo done",
        on.display(),
        go.display()
    );
    let workflow =
        format!("on: push\njobs: {{a: {{runs-on: linux, steps: [{{run: \"{script}\"}}]}}}}\n");
    push(&w, &git, &tmp.path().join("work"), &workflow);
    machine.until("the step runs", || on.exists());
    w.s.stop();
    std::fs::write(&go, "").unwrap();
    machine.until("the runner notices", || {
        machine.log().contains("can’t be reached")
    });
    w.s.start_again(&slath_tests::server::slath_bin()).unwrap();
    machine.until("the job is reported", || states(&w.s) == "a success");
    assert!(logs(&w.s).contains("done"));
    // It takes one job and is gone.
    assert!(machine.wait(), "{}", machine.log());
    assert!(!machine.directory.path().join("state/runner.json").exists());
    assert_eq!(w.s.db.query_one("SELECT count(*)::text FROM runners"), "0");
}

const CHECKOUT: &str = "\
on: [push, pull_request]
permissions: {contents: write}
jobs:
  a:
    runs-on: linux
    steps:
      - uses: actions/checkout@v6
        id: code
        with: {persist-credentials: true, fetch-depth: 2}
      - run: |
          echo \"on '$(git branch --show-current)' with $(cat file) and $(git rev-list --count HEAD)\"
          test \"$(git rev-parse HEAD)\" = \"$COMMIT\" && test \"$COMMIT\" = \"$GITHUB_SHA\"
          if [ \"$GITHUB_REF\" = refs/heads/main ]; then git push -q origin HEAD:refs/heads/from-job; fi
        env: {COMMIT: \"${{ steps.code.outputs.commit }}\"}
";

#[test]
fn conf_ci_10_a_job_gets_the_code_and_can_push() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &[]);
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    for text in ["old", "older", "new"] {
        commit(&git, &dir, &[("file", text)]);
    }
    push(&w, &git, &dir, CHECKOUT);
    machine.start();
    machine.until("the job has ended", || states(&w.s) == "a success");
    let line = "on 'main' with new and 2";
    assert!(logs(&w.s).contains(line), "{}", logs(&w.s));
    let main = git.ok(&dir, &["rev-parse", "HEAD"]);
    git.ok(&dir, &["fetch", "-q", "origin", "from-job"]);
    assert_eq!(git.ok(&dir, &["rev-parse", "FETCH_HEAD"]), main);

    // A branch and its merge request, through the copy of the first job.
    git.ok(&dir, &["switch", "-qc", "topic"]);
    commit(&git, &dir, &[("file", "changed")]);
    git.ok(&dir, &["push", "-q", "origin", "topic"]);
    let request = json!({"title": "Change", "source_branch": "topic"});
    open(&w, &w.alice, request);
    let all = "a success, a success, a success";
    machine.until("all jobs have ended", || states(&w.s) == all);
    for line in ["on 'topic' with changed and 2", "on '' with changed and 2"] {
        assert!(logs(&w.s).contains(line), "{line}\n{}", logs(&w.s));
    }
    let copies = machine.directory.path().join("state/git/copies/trusted");
    let copies = std::fs::read_dir(copies).unwrap();
    let copies = copies.filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(copies.count(), 1);
    let log = machine.log();
    assert!(!log.contains("a copy of"), "the copy wasn't used: {log}");
}

/// The composite action of another repository, one of the job's own, and
/// what a job hands on to them.
#[test]
fn conf_ci_10_a_job_uses_actions_of_repositories() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let body = json!({"value": "a long secret"});
    let path = "/api/v1/repos/alice/demo/ci/secrets/KEY";
    let r = w.s.client().api("PUT", path, Some(&w.alice), Some(&body));
    assert_eq!(r.status, 204, "{}", r.body);
    let body = json!({"namespace": "alice", "name": "tools", "visibility": "public"});
    let r =
        w.s.client()
            .api("POST", "/api/v1/repos", Some(&w.alice), Some(&body));
    assert_eq!(r.status, 201, "{}", r.body);

    let tools = tmp.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    git.ok(&tools, &["init", "-qb", "main"]);
    let action = "\
inputs: {who: {default: nobody}, key: {}}
outputs: {said: {value: \"${{ steps.say.outputs.said }}\"}}
runs:
  using: composite
  steps:
    - id: say
      run: |
        sh $GITHUB_ACTION_PATH/../lib.sh $WHO ${#KEY}
        echo said=hello-$WHO >> $GITHUB_OUTPUT
      env: {WHO: \"${{ inputs.who }}\", KEY: \"${{ inputs.key }}\"}
";
    let library = "echo greeting $1 with a key of $2";
    commit(
        &git,
        &tools,
        &[("greet/action.yml", action), ("lib.sh", library)],
    );
    let url = http_url(&w.s, &w.alice, "alice/tools");
    git.ok(&tools, &["push", "-q", &url, "HEAD:main"]);
    let at = git.ok(&tools, &["rev-parse", "HEAD"]);

    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let own = "runs: {using: composite, steps: [{uses: alice/tools/greet@AT, with: {who: own}}]}";
    commit(
        &git,
        &dir,
        &[("ci/own/action.yml", &own.replace("AT", at.trim()))],
    );
    let workflow = "\
on: push
jobs:
  a:
    runs-on: linux
    steps:
      - {uses: alice/tools/greet@AT, id: greet, with: {who: bob, key: \"${{ secrets.KEY }}\"}}
      - uses: actions/checkout@v6
      - uses: ./ci/own
      - {run: echo it said $SAID, env: {SAID: \"${{ steps.greet.outputs.said }}\"}}
";
    let mut machine = Machine::new(&w, 1, &[]);
    machine.start();
    push(&w, &git, &dir, &workflow.replace("AT", at.trim()));
    machine.until("the job has ended", || states(&w.s) == "a success");
    let logs = logs(&w.s);
    for line in [
        "greeting bob with a key of 13",
        "greeting own with a key of 0",
        "it said hello-bob",
        "key: ***",
    ] {
        assert!(logs.contains(line), "{line}\n{logs}");
    }
    // Once, though it's used twice.
    assert_eq!(logs.matches("Fetched the action alice/tools").count(), 1);
}

#[test]
fn conf_ci_07_a_runner_gets_actions_from_the_sources() {
    let w = World::start_with(&format!("{CONFIG}action_sources = [\"bob\"]\n"));
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let at = publish(&w, (&w.bob, "bob/tool"), "internal", tmp.path());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let workflow = "\
on: push
jobs:
  a: {runs-on: linux, steps: [{uses: acme/tool@AT}]}
  b: {runs-on: linux, steps: [{run: echo never}, {uses: acme/missing@AT}]}
";
    let mut machine = Machine::new(&w, 1, &[]);
    machine.start();
    push(&w, &git, &dir, &workflow.replace("AT", &at));
    machine.until("the jobs have ended", || {
        !states(&w.s).contains("running") && !states(&w.s).contains("queued")
    });
    let logs = logs(&w.s);
    assert!(
        states(&w.s).starts_with("a success, b "),
        "{}",
        states(&w.s)
    );
    assert!(!states(&w.s).ends_with("success"), "{}", states(&w.s));
    let fetched = format!(
        "Fetched the action acme/tool from bob/tool at {}",
        &at[..12]
    );
    for line in [&*fetched, "I am bob/tool"] {
        assert!(logs.contains(line), "{line}\n{logs}");
    }
    // Nothing ran before it was clear that something is missing.
    assert!(!logs.contains("never\n"), "{logs}");
    let why =
        w.s.db
            .query_one("SELECT message FROM ci_jobs WHERE key = 'b'");
    assert!(
        why.starts_with("`acme/missing`: This server has no repository"),
        "{why}"
    );
    assert!(
        why.contains("actions-mirror sync https://github.com/acme/missing"),
        "{why}"
    );
}

const ECHO: &str = "\
on: [push, pull_request]
run-name: \"${{ github.event.pull_request.title }} ${{ github.event.head_commit.message }}\"
env: {BRANCH: \"${{ github.head_ref || github.ref_name }}\"}
jobs:
  a:
    name: \"${{ github.head_ref }} in ${{ github.event.pull_request.title }}\"
    runs-on: linux
    steps:
      - name: \"${{ github.event.pull_request.title }}\"
        env:
          TITLE: \"${{ github.event.pull_request.title }}\"
          MESSAGE: \"${{ github.event.head_commit.message }}\"
        run: printf 'branch %s\\ntitle %s\\n%s\\n' \"$BRANCH\" \"$TITLE\" \"$MESSAGE\"
      - uses: actions/checkout@v6
        with: {ref: \"${{ github.head_ref || github.ref }}\"}
      - run: find $HOME $GITHUB_WORKSPACE $RUNNER_TEMP -name '*wned*' -not -path '*/.git/*'; echo looked
";

/// Whoever opens a merge request chooses the names and the title.
#[test]
fn conf_ci_07_names_and_titles_never_run_as_code() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    let mut machine = Machine::new(&w, 2, &[]);
    machine.start();
    push(&w, &git, &dir, ECHO);
    // Spaces aren't allowed in a branch's name, but this is as good.
    let branch = "x`touch${IFS}$HOME/pwned`$(touch${IFS}$HOME/pwned);touch${IFS}$HOME/pwned;'\"";
    let title =
        "`touch $HOME/pwned` $(touch $HOME/pwned)\"; touch $HOME/pwned; ' ${{ github.token }}";
    let message = "One\n\n::set-output name=a::pwned\n::add-path::/pwned\n$(touch $HOME/pwned)";
    git.ok(&dir, &["switch", "-qc", branch]);
    git.ok(&dir, &["commit", "-q", "--allow-empty", "-m", message]);
    git.ok(&dir, &["push", "-q", "origin", branch]);
    open(
        &w,
        &w.alice,
        json!({"title": title, "source_branch": branch}),
    );
    machine.until("the jobs have ended", || {
        let all =
            "SELECT count(*) || ' ' || count(*) FILTER (WHERE finished_at IS NULL) FROM ci_jobs";
        w.s.db.query_one(all) == "3 0"
    });
    let ends = "SELECT string_agg(DISTINCT state, ',') FROM ci_jobs";
    let logs = logs(&w.s);
    assert_eq!(w.s.db.query_one(ends), "success", "{logs}");
    for line in [
        format!("branch {branch}\n"),
        format!("title {title}\n"),
        "$(touch $HOME/pwned)\n".to_owned(),
    ] {
        assert!(logs.contains(&line), "{line}\n{logs}");
    }
    assert_eq!(logs.matches("\nlooked").count(), 3, "{logs}");
    assert!(!logs.contains("/pwned\nlooked"), "{logs}");
}

const ARTIFACTS: &str = "\
on: push
jobs:
  build:
    runs-on: linux
    steps:
      - run: mkdir -p out/sub; echo one > out/1; echo two > out/sub/2; head -c 5000000 /dev/zero > big
      - {uses: actions/upload-artifact@v7, with: {name: out, path: out}}
      - id: big
        uses: actions/upload-artifact@v7
        with: {name: big, path: big, retention-days: 2}
      - run: echo \"at $URL\"
        env: {URL: \"${{ steps.big.outputs.artifact-url }}\"}
  use:
    runs-on: linux
    needs: build
    steps:
      - {uses: actions/download-artifact@v8, with: {name: out, path: here}}
      - {uses: actions/download-artifact@v8}
      - run: cat here/1 out/sub/2; wc -c < big/big
";

#[test]
fn conf_ci_10_a_job_gets_what_another_has_kept() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let mut machine = Machine::new(&w, 1, &[]);
    push(&w, &git, &tmp.path().join("work"), ARTIFACTS);
    machine.start();
    let all = "build success, use success";
    machine.until("the jobs have ended", || states(&w.s) == all);
    let logs = logs(&w.s);
    let url = format!("at {}/alice/demo/runs/1", w.s.base());
    for line in ["one", "two", "5000000", &url] {
        assert!(
            logs.lines().any(|known| known.ends_with(line)),
            "{line}: {logs}"
        );
    }
    let kept = "SELECT string_agg(name || ' ' || coalesce(file, 'zip'), ', ' ORDER BY name)
        FROM ci_artifacts";
    assert_eq!(w.s.db.query_one(kept), "big big, out zip");
}

const CACHE: &str = "\
on: push
jobs:
  build:
    runs-on: linux
    steps:
      - id: deps
        uses: actions/cache@v5
        with:
          path: |
            ~/.deps
            tools
          key: KEY
          restore-keys: deps-
      - run: echo \"hit <$HIT> from <$FROM>\"; cat ~/.deps/x tools/y || true
        env:
          HIT: \"${{ steps.deps.outputs.cache-hit }}\"
          FROM: \"${{ steps.deps.outputs.cache-matched-key }}\"
      - if: steps.deps.outputs.cache-hit != 'true'
        run: |
          mkdir -p ~/.deps tools
          echo home-$GITHUB_RUN_NUMBER > ~/.deps/x
          echo work-$GITHUB_RUN_NUMBER > tools/y
";

#[test]
fn conf_ci_10_a_later_run_finds_what_an_earlier_one_left() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runs = std::cell::Cell::new(0);
    // Each run is on a machine of its own.
    let run = |workflow: &str, result: &str| {
        let before = logs(&w.s);
        let workflow = format!("# {}\n{workflow}", runs.get());
        push(&w, &git, &tmp.path().join("work"), &workflow);
        runs.set(runs.get() + 1);
        let mut machine = Machine::new(&w, 1, &[]);
        machine.start();
        let done = format!(
            "SELECT count(*)::text FROM workflow_runs WHERE number = {} AND state = '{result}'",
            runs.get()
        );
        machine.until("the run has ended", || w.s.db.query_one(&done) == "1");
        // The logs are in no particular order.
        let known: std::collections::HashSet<_> = before.lines().collect();
        let all = logs(&w.s);
        let new = all.lines().filter(|line| !known.contains(line));
        new.map(|line| format!("{line}\n")).collect::<String>()
    };
    let keys = || {
        w.s.db
            .query_one("SELECT string_agg(key, ' ' ORDER BY key) FROM ci_caches")
    };
    let has = |log: &str, lines: &[&str]| {
        for line in lines {
            assert!(log.contains(line), "{line} isn't in\n{log}");
        }
    };
    let first = run(&CACHE.replace("KEY", "deps-1"), "success");
    let lines = [
        "There’s no cache for `deps-1` yet.",
        "hit <> from <>",
        "Saved `deps-1`: 2 files",
    ];
    has(&first, &lines);
    let second = run(&CACHE.replace("KEY", "deps-1"), "success");
    let lines = [
        "Restored `deps-1`: 2 files",
        "hit <true> from <deps-1>",
        "home-1",
        "work-1",
    ];
    has(&second, &lines);
    assert!(!second.contains("After the job"), "{second}");
    let third = run(&CACHE.replace("KEY", "deps-2"), "success");
    has(
        &third,
        &["hit <false> from <deps-1>", "Saved `deps-2`: 2 files"],
    );
    assert_eq!(keys(), "deps-1 deps-2");

    // What a failed job leaves may be incomplete.
    let steps = "      - uses: actions/cache/restore@v5
        with: {path: x, key: x, fail-on-cache-miss: true}\n";
    let fourth = run(
        &format!("{}{steps}", CACHE.replace("KEY", "deps-3")),
        "failure",
    );
    has(&fourth, &["##[error]There’s no cache for `x` yet."]);
    assert_eq!(keys(), "deps-1 deps-2");

    // Nothing to save, and a step that only saves or only looks.
    let steps = "\
on: push
jobs:
  build:
    runs-on: linux
    steps:
      - {uses: actions/cache/save@v5, with: {path: nothing, key: none}}
      - run: echo a > a
      - {uses: actions/cache/save@v5, with: {path: a, key: a}}
      - run: rm a
      - {uses: actions/cache/restore@v5, with: {path: a, key: a, lookup-only: true}}
      - run: test ! -e a
      - {uses: actions/cache/restore@v5, with: {path: a, key: a}}
      - run: cat a
      - {uses: actions/cache/save@v5, with: {path: a, key: a}}
";
    let fifth = run(steps, "success");
    let lines = [
        "##[warning]The job goes on without the cache: there are no files at its `path`.",
        "Saved `a`: 1 file",
        "There’s a cache `a`: ",
        "Restored `a`: 1 file",
        "There’s a cache `a` already.",
    ];
    has(&fifth, &lines);
}
