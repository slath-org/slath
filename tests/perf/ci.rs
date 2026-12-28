// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI speed: how long it takes from a push to the first step of a job, to
//! check out a repository, and to restore a cache, with the real runner.
//!
//! Settings: `SLATH_BENCH_CI_RUNS` (of each kind, default 2),
//! `SLATH_BENCH_CI_FILES` (in the large repository, default 300),
//! `SLATH_BENCH_CI_CACHE_MIB` (default 2), and `SLATH_BENCH_CI_ENGINE`
//! (`podman` or `docker`; without it, jobs run directly on the machine).

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::{GitClient, TestServer, runner_bin};
use tempfile::TempDir;

use crate::{PW, environment, quantile, ran_on, setting, write_report};

/// Files of 4 KiB in the small repository.
const FEW: u64 = 100;

/// One workflow for each kind; a push to the branch of that name starts it.
fn workflows(cache_mib: u64) -> [(&'static str, String); 3] {
    let workflow = |name: &str, steps: &str| {
        let on = format!("on: {{push: {{branches: ['{name}']}}}}");
        format!("{on}\njobs: {{a: {{runs-on: linux, steps: [{steps}]}}}}\n")
    };
    // Not every `head` knows `M`.
    let bytes = cache_mib * 1024 * 1024;
    let fill = format!("mkdir -p big && head -c {bytes} /dev/urandom > big/file");
    let cache = format!(
        "{{id: big, uses: actions/cache@v5, with: {{path: big, key: big}}}}, \
         {{if: \"steps.big.outputs.cache-hit != 'true'\", run: '{fill}'}}"
    );
    [
        ("start", workflow("start", "{run: ':'}")),
        (
            "checkout",
            workflow("checkout", "{uses: actions/checkout@v6}"),
        ),
        ("cache", workflow("cache", &cache)),
    ]
}

/// The runner on its machine. Killed at the end.
struct Runner {
    directory: TempDir,
    process: Child,
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Runner {
    fn start(s: &TestServer, registration: &str, engine: Option<&str>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let mut config = format!("state_dir = {state:?}\n");
        if let Some(engine) = engine {
            config += &format!("[container]\nengine = {engine:?}\nimage = \"busybox:1.37\"\n");
        }
        let file = directory.path().join("config.toml");
        std::fs::write(&file, config).unwrap();
        let command = |arguments: &[&str]| {
            let mut command = Command::new(runner_bin());
            command.arg("--config").arg(&file).args(arguments);
            command.env_remove("GITHUB_ACTIONS").stdin(Stdio::null());
            command
        };
        let mut register = command(&["register", &s.base(), "--name", "bench"]);
        if engine.is_none() {
            register.arg("--host");
        }
        let register = register.env("SLATH_RUNNER_TOKEN", registration).output();
        let said = register.unwrap();
        assert!(
            said.status.success(),
            "{}",
            String::from_utf8_lossy(&said.stderr)
        );
        let log = std::fs::File::create(directory.path().join("log")).unwrap();
        let process = command(&["run"]).stderr(log).spawn().unwrap();
        Self { directory, process }
    }

    /// As if it had never seen a repository.
    fn forget(&self) {
        let copies = self.directory.path().join("state/copies");
        if copies.exists() {
            std::fs::remove_dir_all(copies).unwrap();
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.directory.path().join("log")).unwrap()
    }
}

/// When things happened after a push, in milliseconds.
struct Times {
    queued: f64,
    assigned: f64,
    first_step: f64,
    /// How long each step took.
    steps: Vec<f64>,
}

struct Bench {
    s: TestServer,
    token: String,
    git: GitClient,
    runner: Runner,
}

impl Bench {
    /// Fills a repository with files that don't compress to nothing.
    fn repository(&self, work: &Path, name: &str, files: u64, cache_mib: u64) {
        let git = &self.git;
        git.ok(work, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(work.join(".slath/workflows")).unwrap();
        for (kind, text) in workflows(cache_mib) {
            std::fs::write(work.join(format!(".slath/workflows/{kind}.yml")), text).unwrap();
        }
        let mut state = 1u64;
        for n in 0..files {
            let directory = work.join(format!("d{}", n / 100));
            std::fs::create_dir_all(&directory).unwrap();
            let line = |_| {
                // Any numbers will do.
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(n);
                format!("{state:016x}{:016x}\n", state.rotate_left(17))
            };
            let text: String = (0..124).map(line).collect();
            std::fs::write(directory.join(format!("{n}.txt")), text).unwrap();
        }
        git.ok(work, &["add", "."]);
        git.ok(work, &["commit", "-q", "-m", "Files"]);
        let base = self.s.base();
        let base = base.trim_start_matches("http://");
        let url = format!("http://git:{}@{base}/alice/{name}.git", self.token);
        git.ok(work, &["remote", "add", "origin", &url]);
        git.ok(work, &["push", "-q", "origin", "main"]);
    }

    /// Pushes a small change to the branch of a kind, and waits for its job.
    fn push(&self, work: &Path, kind: &str) -> Times {
        let newest = |what: &str| {
            let sql = format!(
                "SELECT {what} FROM workflow_runs r LEFT JOIN ci_jobs j ON j.run_id = r.id ORDER BY r.created_at DESC LIMIT 1"
            );
            self.s.db.query_one(&sql)
        };
        let count = "SELECT count(*)::text FROM workflow_runs";
        let before = self.s.db.query_one(count);
        std::fs::write(work.join("change.txt"), format!("{kind} {before}\n")).unwrap();
        self.git.ok(work, &["add", "."]);
        self.git.ok(work, &["commit", "-q", "-m", "Change"]);
        let to = format!("+HEAD:refs/heads/{kind}");
        self.git.ok(work, &["push", "-q", "origin", &to]);
        let start = Instant::now();
        while self.s.db.query_one(count) == before
            || newest("(r.finished_at IS NOT NULL)::text") != "true"
        {
            let log = || format!("{}\n{}", self.runner.log(), self.s.log());
            assert!(
                start.elapsed() < Duration::from_secs(600),
                "{kind}: {}",
                log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(newest("r.state"), "success", "{}", self.runner.log());
        let ms =
            |time: &str| format!("extract(epoch FROM j.{time} - r.triggered_at)::float8 * 1000");
        let row = newest(&format!(
            "json_build_array({}, {}, j.steps)::text",
            ms("queued_at"),
            ms("started_at")
        ));
        let row: Value = serde_json::from_str(&row).unwrap();
        let assigned = row[1].as_f64().unwrap();
        let steps = row[2].as_array().unwrap();
        let of = |step: &Value, name: &str| step["finished"][name].as_f64().unwrap_or(0.0);
        Times {
            queued: row[0].as_f64().unwrap(),
            assigned,
            first_step: assigned + of(&steps[0], "started_ms"),
            steps: steps.iter().map(|step| of(step, "took_ms")).collect(),
        }
    }
}

/// What was measured several times.
struct Measured {
    name: String,
    times: Vec<f64>,
}

impl Measured {
    fn new(name: impl Into<String>, mut times: Vec<f64>) -> Self {
        times.sort_by(f64::total_cmp);
        Self {
            name: name.into(),
            times,
        }
    }

    fn row(&self) -> String {
        let of = |q| quantile(&self.times, q);
        format!("| {} | {:.0} | {:.0} |\n", self.name, of(0.5), of(0.95))
    }

    fn json(&self) -> Value {
        json!({
            "what": self.name,
            "runs": self.times.len(),
            "p50_ms": quantile(&self.times, 0.5),
            "p95_ms": quantile(&self.times, 0.95),
        })
    }
}

#[test]
fn conf_perf_06_ci_speed_is_measured() {
    let runs = setting("SLATH_BENCH_CI_RUNS", 2);
    let many = setting("SLATH_BENCH_CI_FILES", 300);
    let cache_mib = setting("SLATH_BENCH_CI_CACHE_MIB", 2);
    let engine = std::env::var("SLATH_BENCH_CI_ENGINE").ok();
    let engine = engine.filter(|engine| !engine.is_empty());
    let s = TestServer::start_full(&[], "[ci]\nenabled = true\n");
    s.create_user("alice", PW, true);
    let mut alice = s.login("alice", PW);
    create_repo(&mut alice, "alice", "small", "private");
    create_repo(&mut alice, "alice", "large", "private");
    let token = create_token(&mut alice, "bench", &["repo:write", "admin"]);
    // One for both repositories.
    let path = "/api/v1/admin/ci/runners/registration-token";
    let r = s.client().api("POST", path, Some(&token), None);
    assert_eq!(r.status, 201, "{}", r.body);
    let registration = r.json()["token"].as_str().unwrap().to_owned();
    let runner = Runner::start(&s, &registration, engine.as_deref());
    let b = Bench {
        git: GitClient::new(),
        s,
        token,
        runner,
    };
    let work = tempfile::tempdir().unwrap();
    let times = |kind: &str, name: &str, prepare: &dyn Fn()| -> Vec<Times> {
        let work = work.path().join(name);
        let one = |_| {
            prepare();
            b.push(&work, kind)
        };
        (0..runs).map(one).collect()
    };
    let mut measured = Vec::new();
    for (name, files) in [("small", FEW), ("large", many)] {
        let at = work.path().join(name);
        std::fs::create_dir_all(&at).unwrap();
        b.repository(&at, name, files, cache_mib);
        if name == "small" {
            let all = times("start", name, &|| {});
            let part = |of: fn(&Times) -> f64| all.iter().map(of).collect::<Vec<_>>();
            measured.push(Measured::new(
                "**Push to first step**",
                part(|t| t.first_step),
            ));
            measured.push(Measured::new("– until the job waits", part(|t| t.queued)));
            let gets = part(|t| t.assigned - t.queued);
            measured.push(Measured::new("– until a runner has it", gets));
            let begins = part(|t| t.first_step - t.assigned);
            measured.push(Measured::new("– until its first step runs", begins));
        }
        for (how, is_cold) in [("cold", true), ("warm", false)] {
            let prepare = || {
                if is_cold {
                    b.runner.forget();
                }
            };
            let all = times("checkout", name, &prepare);
            let all = all.iter().map(|t| t.steps[0]).collect();
            measured.push(Measured::new(
                format!("Checkout of {files} files, {how} runner"),
                all,
            ));
        }
    }
    let small = work.path().join("small");
    b.push(&small, "cache");
    let restored = times("cache", "small", &|| {});
    let restored = restored.iter().map(|t| t.steps[0]).collect();
    measured.push(Measured::new(
        format!("Restoring a cache of {cache_mib} MiB"),
        restored,
    ));

    let mut report = environment(&b.git, &b.s.data_dir());
    let jobs_run = engine.unwrap_or_else(|| "on the machine".to_owned());
    let rows: String = measured.iter().map(Measured::row).collect();
    let more = format!("| Jobs run | {jobs_run} |\n");
    let md = format!(
        "## CI speed\n\n| {runs} runs each | p50, ms | p95, ms |\n| --- | ---: | ---: |\n{rows}\n{}",
        ran_on(&report, &more)
    );
    let all: Vec<Value> = measured.iter().map(Measured::json).collect();
    let more = json!({"schema": "slath-ci-speed/1", "jobs_run": jobs_run, "measured": all});
    let more = more.as_object().unwrap().clone();
    report.as_object_mut().unwrap().extend(more);
    write_report("ci-speed", &report, &md);
}
