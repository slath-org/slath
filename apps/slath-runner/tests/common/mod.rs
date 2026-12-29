// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Whole jobs, with the helper on this machine.

mod built;

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_runner_lib::git::Git;
use slath_runner_lib::log::Log;
use slath_runner_lib::place::Place;
use slath_runner_lib::steps::{Machine, Stop, Work, lock};
use slath_runner_lib::store::Store;
use slath_runner_protocol::Task;
use slath_runner_protocol::report::{End, StepState};

/// How a job ended, its log, and the outcomes of its steps.
pub struct Done {
    pub end: End,
    pub log: Vec<String>,
    pub outcomes: Vec<String>,
    pub took: Duration,
}

pub struct Job {
    pub task: Value,
    pub limit: Duration,
    /// When it's cancelled.
    pub cancel_after: Option<Duration>,
    /// What's in the workspace, by path.
    pub files: Vec<(&'static str, String)>,
    /// What the image sets.
    pub image: Vec<(&'static str, &'static str)>,
    /// Where the repositories of its server are.
    pub server: String,
    /// Where it keeps artifacts and caches.
    pub store: Option<Arc<dyn Store>>,
}

impl Job {
    pub fn new(steps: &Value) -> Self {
        let github = json!({
            "sha": "abc", "ref_name": "main", "run_id": "7", "token": null,
            "event": {"n": 1}, "repositoryUrl": "x",
        });
        let task = json!({
            "id": "1", "trust": "trusted", "token": "the-token",
            "secrets": {"KEY": "it's secret"},
            "contexts": {"github": github, "matrix": {"os": "a"}},
            "job": {"id": "a", "name": "a", "steps": steps},
            "limits": {"seconds": 60, "log_bytes": 1_000_000, "output_bytes": 1000,
                "report_bytes": 10_000_000},
            "script_inputs": [],
        });
        Self {
            task,
            limit: Duration::from_secs(60),
            cancel_after: None,
            files: Vec::new(),
            image: Vec::new(),
            server: "http://localhost".to_owned(),
            store: None,
        }
    }

    pub fn run(self) -> Done {
        let directory = tempfile::tempdir().unwrap();
        // On macOS, it's behind a symbolic link.
        let root = directory.path().canonicalize().unwrap();
        for name in ["work", "temp", "home"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        for (path, text) in &self.files {
            write(&root.join("work").join(path), text);
        }
        let mut helper = Command::new(built::runner_bin())
            .arg("inside")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(self.image)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let task: Task = serde_json::from_value(self.task).unwrap();
        let log = Arc::new(Mutex::new(Log::new(&task)));
        let (orders, answers) = (helper.stdin.take().unwrap(), helper.stdout.take().unwrap());
        let print = {
            let log = log.clone();
            move |line: &str| lock(&log).printed(line)
        };
        let place = Place::new(orders, answers, print).unwrap();
        let machine = Machine {
            name: "m".to_owned(),
            os: "Linux",
            arch: "X64",
        };
        let git = Git {
            server: self.server,
            directory: root.join("git"),
            ca_file: None,
            keeps_copies: false,
        };
        let stop = Stop::default();
        let start = Instant::now();
        let end = std::thread::scope(|scope| {
            if let Some(after) = self.cancel_after {
                let stop = &stop;
                scope.spawn(move || {
                    std::thread::sleep(after);
                    stop.cancel();
                });
            }
            let work = Work {
                task: &task,
                place: &place,
                log: &log,
                machine: &machine,
                git: &git,
                store: self.store.as_deref(),
                helper: built::runner_bin(),
                services: vec![("db".to_owned(), vec![(5432, 5433)])],
                root: root.to_str().unwrap().to_owned(),
                stop: &stop,
                deadline: start + self.limit,
            };
            work.run().unwrap()
        });
        drop(place);
        assert!(helper.wait().unwrap().success());
        let report = lock(&log).report();
        let outcome = |state| match state {
            StepState::Finished {
                outcome, exit_code, ..
            } => match exit_code {
                Some(code) => format!("{outcome:?} {code}"),
                None => format!("{outcome:?}"),
            },
            other => format!("{other:?}"),
        };
        let root = root.to_str().unwrap();
        Done {
            end,
            log: report
                .rows
                .iter()
                .map(|row| row.text.replace(root, "ROOT"))
                .collect(),
            outcomes: report
                .steps
                .iter()
                .map(|step| outcome(step.state))
                .collect(),
            took: start.elapsed(),
        }
    }
}

pub fn run(script: &str) -> Value {
    json!({"action": {"run": {"script": script}}})
}

/// A step with more settings than its script.
pub fn with(script: &str, settings: Value) -> Value {
    let mut step = run(script);
    let Value::Object(settings) = settings else {
        panic!("not an object")
    };
    step.as_object_mut().unwrap().extend(settings);
    step
}

/// Only what the scripts print.
pub fn printed(done: &Done) -> Vec<&str> {
    let mut is_script = false;
    let mut lines = Vec::new();
    for line in &done.log {
        if line.starts_with("##[group]") {
            is_script = true;
        } else if line == "##[endgroup]" {
            is_script = false;
        } else if !is_script {
            lines.push(line.as_str());
        }
    }
    lines
}

/// Writes a file, and makes its directory.
pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
