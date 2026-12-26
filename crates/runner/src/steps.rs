// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Works on the steps of a job, one after the other, in the place where
//! they run.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use slath_runner_protocol::report::{End, JobResult, Outcome};
use slath_runner_protocol::{Action, Shell, Source, Step, Task};
use slath_workflow::expr::{Object, Value};

use crate::checkout::{Of, Request};
use crate::engine::{self, Until};
use crate::env_file::{paths, values, why_not_variable};
use crate::git::{self, Git};
use crate::log::Log;
use crate::place::{self, Ended, Place, Program, Workspace};
use crate::state::{JobState, Left, Pairs, Prepared};

/// How long the steps that run in any case may take once a job was
/// cancelled or its time is up. The server gives it up after ten minutes.
const EXTRA: Duration = Duration::from_secs(5 * 60);

/// The most that a step may write to its file for variables or paths.
const MOST_ENV: u64 = 1024 * 1024;

pub type SharedLog = Arc<Mutex<Log>>;

pub fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the server or the machine's owner wants of a running job.
#[derive(Debug, Default)]
pub struct Stop {
    cancelled: AtomicBool,
    dropped: AtomicBool,
}

impl Stop {
    /// Stops the step that runs. Steps that ask for it still run.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Stops everything at once.
    pub fn give_up(&self) {
        self.dropped.store(true, Ordering::Relaxed);
        self.cancel();
    }

    pub fn is_given_up(&self) -> bool {
        self.dropped.load(Ordering::Relaxed)
    }

    /// For what comes before the first step.
    pub fn until(&self, deadline: Instant) -> Until<'_> {
        Until {
            deadline,
            cancelled: &self.cancelled,
        }
    }
}

/// What a job learns about the runner.
#[derive(Debug, Clone)]
pub struct Machine {
    pub name: String,
    /// As GitHub names them: `Linux`, `macOS`.
    pub os: &'static str,
    /// As GitHub names them: `X64`, `ARM64`.
    pub arch: &'static str,
}

/// A service, and its ports: inside its container and at `localhost`.
pub type Ports = Vec<(String, Vec<(u16, u16)>)>;

pub struct Work<'a> {
    pub task: &'a Task,
    pub place: &'a Place,
    pub log: &'a Mutex<Log>,
    pub machine: &'a Machine,
    pub git: &'a Git,
    pub services: Ports,
    /// The directory with `work`, `temp`, and `home`.
    pub root: String,
    pub stop: &'a Stop,
    pub deadline: Instant,
}

/// Where a step can leave something, each a file of its own.
const FILES: [&str; 5] = ["OUTPUT", "ENV", "PATH", "STATE", "STEP_SUMMARY"];

impl Work<'_> {
    /// Runs all steps and says how the job ended. An error says why it
    /// can't go on, which isn't the fault of its code.
    pub fn run(mut self) -> Result<End, place::Error> {
        let files = Workspace {
            place: self.place,
            path: self.directory("work"),
        };
        let runner = self.runner();
        let state = JobState::new(self.task, runner, &self.directory("work"), files);
        let mut state = match state {
            Ok(state) => state,
            Err(why) => return Ok(failed(why)),
        };
        for (name, ports) in &self.services {
            state.add_service(name, ports);
        }
        let env = match self.job_env(&state) {
            Ok(env) => env,
            Err(why) => return Ok(failed(why)),
        };
        let event = field(self.task, "event").unwrap_or(Value::Null);
        let event_path = self.directory("temp/event.json");
        self.place.write(&event_path, event.to_json().as_bytes())?;

        let (mut is_cancelled, mut is_late) = (false, false);
        for (n, step) in (0..).zip(&self.task.job.steps) {
            if self.stop.cancelled.load(Ordering::Relaxed) && !is_cancelled {
                is_cancelled = true;
                state.cancel();
                self.deadline = Instant::now() + EXTRA;
            }
            if self.stop.dropped.load(Ordering::Relaxed) {
                break;
            }
            let prepared = match state.prepare(step) {
                Ok(Some(prepared)) => prepared,
                Ok(None) => {
                    lock(self.log).finish_step(n, Outcome::Skipped);
                    state.finished(step, Outcome::Skipped, Left::default());
                    continue;
                }
                Err(why) => {
                    let mut log = lock(self.log);
                    log.start_step(n);
                    log.error(&why);
                    log.finish_step(n, Outcome::Failure);
                    state.finished(step, Outcome::Failure, Left::default());
                    continue;
                }
            };
            lock(self.log).start_step(n);
            let started = Instant::now();
            let (ended, left) = self.step(n, step, &prepared, &env, &state, is_cancelled)?;
            let mut outcome = match &ended {
                Ended::Code(0) => Outcome::Success,
                Ended::Cancelled => Outcome::Cancelled,
                _ => Outcome::Failure,
            };
            let why = match ended {
                Ended::Code(0) | Ended::Cancelled => None,
                Ended::Code(code) => Some(format!("The step ended with exit code {code}.")),
                Ended::Signal(signal) => Some(format!("Signal {signal} ended the step.")),
                Ended::NotStarted(why) => Some(why),
                Ended::TookTooLong if Instant::now() >= self.deadline => {
                    is_late = true;
                    self.deadline = Instant::now() + EXTRA;
                    Some("The job has used up its time.".to_owned())
                }
                Ended::TookTooLong => {
                    let time = started.elapsed().as_secs();
                    Some(format!(
                        "The step was stopped after {time} s, its `timeout-minutes`."
                    ))
                }
            };
            let mut log = lock(self.log);
            if let Some(why) = why {
                log.error(&why);
            }
            let left = left.unwrap_or_else(|why| {
                log.error(&why);
                if outcome == Outcome::Success {
                    outcome = Outcome::Failure;
                }
                Left::default()
            });
            if outcome == Outcome::Failure && prepared.ignores_failure && !is_late {
                outcome = Outcome::IgnoredFailure;
            }
            log.finish_step(n, outcome);
            state.finished(step, outcome, left);
        }
        if self.stop.cancelled.load(Ordering::Relaxed) {
            state.cancel();
        }
        Ok(self.end(&state, is_late))
    }

    fn end(&self, state: &JobState<Workspace<'_>>, is_late: bool) -> End {
        let result = state.result();
        let mut outputs = BTreeMap::new();
        match state.outputs(&self.task.job.outputs) {
            Ok(all) => {
                let mut log = lock(self.log);
                for (name, value) in all {
                    // Other jobs and the page would show it.
                    if log.is_secret(&value) {
                        log.say(&format!(
                            "The output `{name}` is left out, since it has a secret in it."
                        ));
                    } else {
                        outputs.insert(name, value);
                    }
                }
            }
            Err(why) => return failed(why),
        }
        let size: usize = outputs
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum();
        let most = self.task.limits.output_bytes;
        if size as u64 > most {
            return failed(format!("The job's outputs have more than {most} bytes."));
        }
        let minutes = self.task.limits.seconds.div_ceil(60);
        let late = format!("The job took longer than the {minutes} min that it may take.");
        End {
            result,
            message: is_late.then_some(late),
            outputs,
        }
    }

    /// Runs one step, and reads what it has left. The inner error is one of
    /// the step.
    fn step(
        &self,
        n: u32,
        step: &Step,
        prepared: &Prepared,
        job_env: &Pairs,
        state: &JobState<Workspace<'_>>,
        is_cancelled: bool,
    ) -> Result<(Ended, Result<Left, String>), place::Error> {
        let (script, shell) = match &step.action {
            Action::Run { script, shell, .. } => (script, shell),
            Action::Use {
                action: Source::BuiltIn(name),
                ..
            } if name == "actions/checkout" => {
                return self.checkout(state.name(step), prepared, is_cancelled);
            }
            Action::Use { .. } => {
                let why = "This version of the runner can't run this action yet.".to_owned();
                return Ok((Ended::NotStarted(why), Ok(Left::default())));
            }
        };
        {
            let mut log = lock(self.log);
            log.say(&format!("##[group]{}", state.name(step)));
            for line in script.trim_end().lines() {
                log.say(line);
            }
            log.say("##[endgroup]");
        }
        let mut env = job_env.clone();
        for (name, value) in &prepared.env {
            set(&mut env, name, value);
        }
        self.own_env(&mut env);
        let action = step.id.as_deref().unwrap_or("__run");
        set(&mut env, "GITHUB_ACTION", action);
        for file in FILES {
            let path = self.file(n, file);
            self.place.write(&path, b"")?;
            set(&mut env, &format!("GITHUB_{file}"), &path);
        }
        if !state.paths().is_empty() {
            let known = env.iter().find(|(name, _)| name == "PATH");
            let known = known.map(|(_, value)| value.clone());
            let all = state.paths().iter().cloned().chain(known);
            let all = all.collect::<Vec<_>>().join(":");
            set(&mut env, "PATH", &all);
        }
        let file = self.directory(&format!("temp/step-{n}.sh"));
        self.place.write(&file, script.as_bytes())?;
        let work = self.directory("work");
        let directory = match &prepared.working_directory {
            Some(path) if path.starts_with('/') => path.clone(),
            Some(path) => format!("{work}/{path}"),
            None => work,
        };
        let until = self.until(prepared, is_cancelled);
        let run = |shell: &str, options: &[&str]| {
            let options = options.iter().copied().chain([file.as_str()]);
            let program = Program {
                name: shell.to_owned(),
                arguments: options.map(str::to_owned).collect(),
                env: env.clone(),
                directory: directory.clone(),
            };
            self.place.run(program, until)
        };
        let mut ended = match shell {
            None => run("bash", &["-e"])?,
            Some(Shell::Bash) => run("bash", &["--noprofile", "--norc", "-eo", "pipefail"])?,
            Some(Shell::Sh) => run("sh", &["-e"])?,
        };
        // Small images have no Bash, and the step hasn't asked for it.
        if matches!(ended, Ended::NotStarted(_)) && shell.is_none() {
            ended = run("sh", &["-e"])?;
        }
        if let Ended::NotStarted(why) = &mut ended {
            *why = format!("The step can't be started in `{directory}`: {why}");
        }
        let left = self.left(n)?;
        Ok((ended, left))
    }

    /// When a step has to end.
    fn until(&self, prepared: &Prepared, is_cancelled: bool) -> Until<'_> {
        let limit = prepared
            .timeout
            .and_then(|time| Instant::now().checked_add(time));
        Until {
            deadline: limit.map_or(self.deadline, |limit| limit.min(self.deadline)),
            cancelled: if is_cancelled {
                &self.stop.dropped
            } else {
                &self.stop.cancelled
            },
        }
    }

    fn checkout(
        &self,
        name: String,
        prepared: &Prepared,
        is_cancelled: bool,
    ) -> Result<(Ended, Result<Left, String>), place::Error> {
        lock(self.log).say(&name);
        let github = match self.task.contexts.get("github") {
            Some(Value::Object(github)) => Object::clone(github),
            _ => Object::default(),
        };
        let request = match Request::new(&prepared.with, &github) {
            Ok(request) => request,
            Err(why) => return Ok((Ended::NotStarted(why), Ok(Left::default()))),
        };
        let of = Of {
            trust: self.task.trust,
            token: &self.task.token,
            github: &github,
        };
        let work = self.directory("work");
        let until = self.until(prepared, is_cancelled);
        let done = self.git.checkout(&request, of, (self.place, &work), until);
        let ended = match done {
            Ok((outputs, line)) => {
                lock(self.log).say(&line);
                let left = Left {
                    outputs,
                    ..Left::default()
                };
                return Ok((Ended::Code(0), Ok(left)));
            }
            Err(git::Error::Place(place::Error::Gone)) => return Err(place::Error::Gone),
            Err(git::Error::Program(engine::Error::Cancelled)) => Ended::Cancelled,
            Err(git::Error::Program(engine::Error::TooLong(_))) => Ended::TookTooLong,
            Err(e) => Ended::NotStarted(e.to_string()),
        };
        Ok((ended, Ok(Left::default())))
    }

    /// What a step has written to its files.
    fn left(&self, n: u32) -> Result<Result<Left, String>, place::Error> {
        let read = |file: &str, most| -> Result<Result<String, String>, place::Error> {
            let (content, is_whole) = match self.place.read(&self.file(n, file), most) {
                Ok(read) => read,
                Err(place::Error::Said(why)) => return Ok(Err(why)),
                Err(gone) => return Err(gone),
            };
            if !is_whole {
                let why = format!("The step wrote more than {most} bytes to `$GITHUB_{file}`.");
                return Ok(Err(why));
            }
            let text = String::from_utf8(content);
            Ok(text.map_err(|_| format!("`$GITHUB_{file}` isn't UTF-8.")))
        };
        let outputs = read("OUTPUT", self.task.limits.output_bytes)?;
        let env = read("ENV", MOST_ENV)?;
        let path = read("PATH", MOST_ENV)?;
        let (summary, _) = match self.place.read(&self.file(n, "STEP_SUMMARY"), 1) {
            Err(place::Error::Gone) => return Err(place::Error::Gone),
            other => other.unwrap_or_default(),
        };
        if !summary.is_empty() {
            lock(self.log).say("Slath doesn't show `$GITHUB_STEP_SUMMARY` yet.");
        }
        Ok((|| {
            let named = |file: &str, e: String| format!("`$GITHUB_{file}`, {e}");
            let left = Left {
                outputs: values(&outputs?).map_err(|e| named("OUTPUT", e))?,
                env: values(&env?).map_err(|e| named("ENV", e))?,
                paths: paths(&path?),
            };
            let mut names = left.env.iter().map(|(name, _)| name);
            match names.find_map(|name| why_not_variable(name)) {
                Some(why) => Err(named("ENV", why)),
                None => Ok(left),
            }
        })())
    }

    /// The variables that every step starts with: those of the image, and
    /// what the workflow says for the container.
    fn job_env(&self, state: &JobState<Workspace<'_>>) -> Result<Pairs, String> {
        let mut env = self.place.env.clone();
        set(&mut env, "HOME", &self.directory("home"));
        set(&mut env, "CI", "true");
        if let Some(container) = &self.task.job.container {
            for (name, value) in state.container_env(&container.env)? {
                set(&mut env, &name, &value);
            }
        }
        Ok(env)
    }

    /// The variables that tell a step what it runs for. A workflow can't
    /// change them.
    fn own_env(&self, env: &mut Pairs) {
        if let Some(Value::Object(github)) = self.task.contexts.get("github") {
            let is_plain = |b: u8| b.is_ascii_lowercase() || b == b'_';
            for (name, value) in github.iter() {
                let is_text = !matches!(value, Value::Null | Value::Object(_) | Value::Array(_));
                // The token only goes to steps that name it.
                if is_text && name != "token" && name.bytes().all(is_plain) {
                    let name = format!("GITHUB_{}", name.to_ascii_uppercase());
                    set(env, &name, &value.to_text());
                }
            }
        }
        let work = self.directory("work");
        let event = self.directory("temp/event.json");
        for (name, value) in [
            // Many tools ask for this one to print annotations.
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_WORKSPACE", &work),
            ("GITHUB_EVENT_PATH", &event),
        ] {
            set(env, name, value);
        }
        for (name, value) in self.runner().iter() {
            let name = format!("RUNNER_{}", name.to_ascii_uppercase());
            set(env, &name, &value.to_text());
        }
    }

    /// The context `runner`.
    fn runner(&self) -> Object {
        let temp = self.directory("temp");
        let tools = self.directory("temp/tools");
        Object::from_iter([
            ("name", self.machine.name.as_str().into()),
            ("os", self.machine.os.into()),
            ("arch", self.machine.arch.into()),
            ("environment", "self-hosted".into()),
            ("temp", temp.as_str().into()),
            ("tool_cache", tools.as_str().into()),
        ])
    }

    fn directory(&self, name: &str) -> String {
        format!("{}/{name}", self.root)
    }

    fn file(&self, n: u32, name: &str) -> String {
        self.directory(&format!("temp/step-{n}-{}", name.to_ascii_lowercase()))
    }
}

/// A field of the context `github`.
fn field(task: &Task, name: &str) -> Option<Value> {
    match task.contexts.get("github") {
        Some(Value::Object(github)) => github.get(name).cloned(),
        _ => None,
    }
}

fn failed(why: String) -> End {
    End {
        result: JobResult::Failure,
        message: Some(why),
        outputs: BTreeMap::new(),
    }
}

fn set(env: &mut Pairs, name: &str, value: &str) {
    match env.iter_mut().find(|(known, _)| known == name) {
        Some((_, known)) => value.clone_into(known),
        None => env.push((name.to_owned(), value.to_owned())),
    }
}
