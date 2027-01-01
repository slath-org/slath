// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Works on the steps of a job, one after the other, in the place where
//! they run.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use slath_runner_protocol::report::{End, JobResult, Outcome};
use slath_runner_protocol::{
    Action, FoundAction, Identity, Shell, Source, Step, Task, WantedAction,
};
use slath_workflow::expr::{Object, Value};

use crate::actions::Post;
use crate::artifacts::Mover;
use crate::cache::{PATIENCE, Wish};
use crate::checkout::{Of, Request};
use crate::engine::{self, Until};
use crate::env_file::{paths, values, why_not_variable};
use crate::git::{self, Git};
use crate::log::{Log, wants_debug};
use crate::place::{self, Ended, Place, Program, Workspace};
use crate::state::{JobState, Left, Pairs, Prepared};
use crate::store::Store;

/// How long the steps that run in any case may take once a job was
/// cancelled or its time is up. The server gives it up after ten minutes.
const EXTRA: Duration = Duration::from_secs(5 * 60);

/// The most that a step may write to its file for variables or paths.
const MOST_ENV: u64 = 1024 * 1024;

pub type SharedLog = Arc<Mutex<Log>>;

pub fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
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

impl Machine {
    /// The one that this program runs on.
    pub fn here(name: String) -> Self {
        Self {
            name,
            os: if cfg!(target_os = "macos") {
                "macOS"
            } else {
                "Linux"
            },
            arch: if cfg!(target_arch = "aarch64") {
                "ARM64"
            } else {
                "X64"
            },
        }
    }
}

/// A service, and its ports: inside its container and at `localhost`.
pub type Ports = Vec<(String, Vec<(u16, u16)>)>;

pub struct Work<'a> {
    pub task: &'a Task,
    pub place: &'a Place,
    pub log: &'a Mutex<Log>,
    pub machine: &'a Machine,
    pub git: &'a Git,
    /// For artifacts, caches, and actions. Without one, there are none.
    pub store: Option<&'a dyn Store>,
    /// This program where the steps run.
    pub helper: String,
    pub services: Ports,
    /// The directory with `work`, `temp`, and `home`.
    pub root: String,
    pub stop: &'a Stop,
    pub deadline: Instant,
}

/// Where an image or a machine says that its tools are.
pub(crate) const TOOLS: &str = "RUNNER_TOOL_CACHE";

/// Where a step can leave something, each a file of its own.
const FILES: [&str; 5] = ["OUTPUT", "ENV", "PATH", "STATE", "STEP_SUMMARY"];

pub(crate) type State<'a> = JobState<Workspace<'a>>;

/// How a step ended, and what it has left or why that can't be read. Nothing
/// says how if it's an action with steps that failed, since they have.
pub(crate) type Done = (Option<Ended>, Result<Left, String>);

/// Why something was over before it had begun.
pub(crate) enum Stopped {
    /// The place is gone, and the job with it.
    Gone,
    Step(Ended),
}

impl Stopped {
    pub fn why(why: impl Into<String>) -> Self {
        Self::Step(Ended::NotStarted(why.into()))
    }

    /// Names the action that it's about.
    pub fn of(self, action: &Source) -> Self {
        match self {
            Self::Step(Ended::NotStarted(why)) => Self::why(format!("`{action}`: {why}")),
            other => other,
        }
    }
}

impl From<place::Error> for Stopped {
    fn from(e: place::Error) -> Self {
        match e {
            place::Error::Gone => Self::Gone,
            place::Error::Said(why) => Self::why(why),
        }
    }
}

impl From<git::Error> for Stopped {
    fn from(e: git::Error) -> Self {
        match e {
            git::Error::Place(e) => e.into(),
            git::Error::Program(engine::Error::Cancelled) => Self::Step(Ended::Cancelled),
            git::Error::Program(engine::Error::TooLong(_)) => Self::Step(Ended::TookTooLong),
            e => Self::why(e.to_string()),
        }
    }
}

/// The action and its step that steps belong to.
#[derive(Clone, Copy)]
pub(crate) struct Around {
    /// When that step has to end, if it says so.
    pub limit: Option<Instant>,
    /// How many actions are around these steps.
    pub level: usize,
}

/// The step whose turn it is.
pub(crate) struct This<'a> {
    pub step: &'a Step,
    pub prepared: Prepared,
    pub limit: Option<Instant>,
    pub level: usize,
}

/// A job at work.
pub(crate) struct Running<'a> {
    pub work: Work<'a>,
    /// The variables that every step starts with.
    env: Pairs,
    /// How many programs have run; each has files of its own.
    programs: usize,
    /// Which repositories have the actions that were asked for.
    pub places: HashMap<WantedAction, FoundAction>,
    /// Where the files of repositories are, by name and commit.
    pub fetched: HashMap<(String, String), String>,
    pub posts: Vec<Post>,
    /// The action whose program after the job failed first.
    pub failed_after: Option<String>,
    /// With which code the last step failed, also one of an action, if it
    /// was a code.
    failed_with: Option<i32>,
    is_cancelled: bool,
    is_late: bool,
}

impl Work<'_> {
    /// Runs all steps and says how the job ended. An error says why it
    /// can't go on, which isn't the fault of its code.
    pub fn run(self) -> Result<End, place::Error> {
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

        let steps = &self.task.job.steps;
        let mut running = Running {
            work: self,
            env,
            programs: 0,
            places: HashMap::new(),
            fetched: HashMap::new(),
            posts: Vec::new(),
            failed_after: None,
            failed_with: None,
            is_cancelled: false,
            is_late: false,
        };
        let done = running.fetch_actions(steps).and_then(|()| {
            running.steps(steps, &mut state, None)?;
            running.after_the_job(&mut state)
        });
        match done {
            Ok(()) => {}
            Err(Stopped::Gone) => return Err(place::Error::Gone),
            Err(Stopped::Step(Ended::Cancelled)) => state.cancel(),
            Err(Stopped::Step(ended)) => {
                let why = running.why(&ended, Instant::now(), None);
                return Ok(failed(why.unwrap_or_default()));
            }
        }
        if running.work.stop.cancelled.load(Ordering::Relaxed) {
            state.cancel();
        }
        Ok(running.end(&state))
    }

    /// The variables that every step starts with: those of the image, and
    /// what the workflow says for the container.
    fn job_env(&self, state: &State<'_>) -> Result<Pairs, String> {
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
        // Tools that sign or that sign in elsewhere look for these.
        if let Some(Identity::Given { url, token }) = &self.task.identity {
            set(env, "ACTIONS_ID_TOKEN_REQUEST_URL", url);
            set(env, "ACTIONS_ID_TOKEN_REQUEST_TOKEN", token.expose());
        }
    }

    /// The context `runner`.
    fn runner(&self) -> Object {
        let temp = self.directory("temp");
        // An image can bring tools along, where actions look for them
        // before they download any.
        let is_there = |(name, at): &&(String, String)| name == TOOLS && at.starts_with('/');
        let tools = self.place.env.iter().find(is_there);
        let tools = tools.map_or_else(|| self.directory("temp/tools"), |(_, at)| at.clone());
        let debug = wants_debug(self.task).then(|| ("debug", "1".into()));
        let all = [
            ("name", self.machine.name.as_str().into()),
            ("os", self.machine.os.into()),
            ("arch", self.machine.arch.into()),
            ("environment", "self-hosted".into()),
            ("temp", temp.as_str().into()),
            ("tool_cache", tools.as_str().into()),
        ];
        all.into_iter().chain(debug).collect()
    }

    fn directory(&self, name: &str) -> String {
        format!("{}/{name}", self.root)
    }
}

impl Running<'_> {
    /// Notes whether the job was stopped, and gives what runs in any case
    /// some time.
    pub fn is_stopped(&mut self) -> bool {
        if !self.is_cancelled && self.work.stop.cancelled.load(Ordering::Relaxed) {
            self.is_cancelled = true;
            self.work.deadline = Instant::now() + EXTRA;
        }
        self.is_cancelled
    }

    /// Runs the steps of the job, or of an action in one of them. What those
    /// have left is for the steps after the action.
    pub fn steps(
        &mut self,
        steps: &[Step],
        state: &mut State<'_>,
        around: Option<Around>,
    ) -> Result<Left, Stopped> {
        let mut all = Left::default();
        // Something that runs in any case begins afresh.
        let was_stopped = self.is_cancelled;
        for (n, step) in (0..).zip(steps) {
            if self.is_stopped() && !was_stopped {
                state.cancel();
            }
            let is_over = |around: Around| around.limit.is_some_and(|at| Instant::now() >= at);
            if self.work.stop.is_given_up() || around.is_some_and(is_over) {
                break;
            }
            // The server knows only the steps of the job.
            let n = around.is_none().then_some(n);
            let prepared = state.prepare(step);
            let is_skipped = matches!(prepared, Ok(None));
            if let Some(n) = n.filter(|_| !is_skipped) {
                lock(self.work.log).start_step(n);
            }
            let (outcome, code, left) = match prepared {
                Ok(None) => (Outcome::Skipped, None, Left::default()),
                Err(why) => {
                    lock(self.work.log).error(&why);
                    (Outcome::Failure, None, Left::default())
                }
                Ok(Some(prepared)) => self.one(step, prepared, state, around)?,
            };
            if outcome == Outcome::Failure {
                self.failed_with = code;
            }
            if let Some(n) = n {
                lock(self.work.log).finish_step(n, outcome, code);
            }
            if around.is_some() {
                all.env.extend(left.env.iter().cloned());
                all.paths.splice(0..0, left.paths.iter().cloned());
            }
            state.finished(step, outcome, left);
        }
        Ok(all)
    }

    /// Runs one step to its end. The code is that of a failure.
    fn one(
        &mut self,
        step: &Step,
        prepared: Prepared,
        state: &State<'_>,
        around: Option<Around>,
    ) -> Result<(Outcome, Option<i32>, Left), Stopped> {
        let started = Instant::now();
        let own = prepared.timeout.and_then(|time| started.checked_add(time));
        let limit = around.and_then(|around| around.limit);
        let this = This {
            step,
            limit: own.into_iter().chain(limit).min(),
            level: around.map_or(0, |around| around.level),
            prepared,
        };
        let (ended, left) = match self.step(&this, state) {
            Ok(done) => done,
            Err(Stopped::Step(ended)) => (Some(ended), Ok(Left::default())),
            Err(gone) => return Err(gone),
        };
        let mut outcome = match &ended {
            Some(Ended::Code(0)) => Outcome::Success,
            Some(Ended::Cancelled) => Outcome::Cancelled,
            _ => Outcome::Failure,
        };
        let code = match &ended {
            Some(Ended::Code(code)) => Some(*code).filter(|code| *code != 0),
            Some(_) => None,
            // One of its steps has failed.
            None => self.failed_with,
        };
        let was_late = self.is_late;
        let why = ended.and_then(|ended| self.why(&ended, started, own));
        let mut log = lock(self.work.log);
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
        let has_used_up_time = self.is_late && !was_late;
        if outcome == Outcome::Failure && this.prepared.ignores_failure && !has_used_up_time {
            outcome = Outcome::IgnoredFailure;
        }
        Ok((outcome, code, left))
    }

    /// What the log says about a program that didn't end well. `own` is when
    /// its step had to end, if that says so.
    pub fn why(&mut self, ended: &Ended, started: Instant, own: Option<Instant>) -> Option<String> {
        match ended {
            Ended::Code(0) | Ended::Cancelled => None,
            Ended::Code(code) => Some(format!("The step ended with exit code {code}.")),
            Ended::Signal(signal) => Some(format!("Signal {signal} ended the step.")),
            Ended::NotStarted(why) => Some(why.clone()),
            Ended::TookTooLong if Instant::now() >= self.work.deadline => {
                self.is_late = true;
                self.work.deadline = Instant::now() + EXTRA;
                Some("The job has used up its time.".to_owned())
            }
            // If it's the step around it that had to end, that says so.
            Ended::TookTooLong => own.filter(|own| Instant::now() >= *own).map(|_| {
                let time = started.elapsed().as_secs();
                format!("The step was stopped after {time} s, its `timeout-minutes`.")
            }),
        }
    }

    fn end(&self, state: &State<'_>) -> End {
        let result = state.result();
        let mut outputs = BTreeMap::new();
        match state.outputs(&self.work.task.job.outputs) {
            Ok(all) => {
                let mut log = lock(self.work.log);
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
        let limits = &self.work.task.limits;
        let most = limits.output_bytes;
        if size as u64 > most {
            return failed(format!("The job’s outputs have more than {most} bytes."));
        }
        let message = if self.is_late {
            let minutes = limits.seconds.div_ceil(60);
            Some(format!(
                "The job took longer than the {minutes} min that it may take."
            ))
        } else {
            let failed = self.failed_after.as_ref();
            // No step shows it.
            failed.map(|name| format!("`{name}` failed after the last step."))
        };
        End {
            result,
            message,
            outputs,
        }
    }

    fn step(&mut self, this: &This<'_>, state: &State<'_>) -> Result<Done, Stopped> {
        match &this.step.action {
            Action::Run { script, shell, .. } => self.script(script, *shell, this, state),
            Action::Use { action, .. } => match action {
                Source::BuiltIn(name) => {
                    let left = match name.as_str() {
                        "actions/checkout" => self.checkout(this, state)?,
                        "actions/upload-artifact" => self.upload(this, state)?,
                        "actions/download-artifact" => self.download(this, state)?,
                        "actions/cache" => self.restore_cache(this, state, true)?,
                        "actions/cache/restore" => self.restore_cache(this, state, false)?,
                        "actions/cache/save" => self.save_cache(this, state)?,
                        _ => {
                            let why = "This version of the runner can’t run this action yet.";
                            return Err(Stopped::why(why));
                        }
                    };
                    Ok((Some(Ended::Code(0)), Ok(left)))
                }
                Source::Local(_) | Source::Remote { .. } => self.action(action, this, state),
            },
        }
    }

    /// Says which action runs, and with what.
    pub fn start_group(&self, state: &State<'_>, this: &This<'_>) {
        let mut log = lock(self.work.log);
        log.say(&format!("##[group]{}", state.name(this.step)));
        for (name, value) in &this.prepared.with {
            log.say(&format!("{name}: {value}"));
        }
        log.say("##[endgroup]");
    }

    fn script(
        &mut self,
        script: &str,
        shell: Option<Shell>,
        this: &This<'_>,
        state: &State<'_>,
    ) -> Result<Done, Stopped> {
        {
            let mut log = lock(self.work.log);
            log.say(&format!("##[group]{}", state.name(this.step)));
            for line in script.trim_end().lines() {
                log.say(line);
            }
            log.say("##[endgroup]");
        }
        let mut env = self.env_of(this, state);
        let files = self.files(&mut env)?;
        let file = self.directory(&format!("temp/step-{files}.sh"));
        self.work.place.write(&file, script.as_bytes())?;
        let work = self.directory("work");
        let directory = match &this.prepared.working_directory {
            Some(path) if path.starts_with('/') => path.clone(),
            Some(path) => format!("{work}/{path}"),
            None => work,
        };
        let run = |shell: &str, options: &[&str]| {
            let options = options.iter().copied().chain([file.as_str()]);
            let program = Program {
                name: shell.to_owned(),
                arguments: options.map(str::to_owned).collect(),
                env: env.clone(),
                directory: directory.clone(),
            };
            self.run(program, this.limit)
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
            *why = format!("The step can’t be started in `{directory}`: {why}");
        }
        Ok((Some(ended), self.left(files)?))
    }

    pub fn run(&self, program: Program, limit: Option<Instant>) -> Result<Ended, place::Error> {
        lock(self.work.log).start_program();
        self.work.place.run(program, self.until(limit))
    }

    /// When something has to end that begins now.
    pub fn until(&self, limit: Option<Instant>) -> Until<'_> {
        let deadline = self.work.deadline;
        Until {
            deadline: limit.map_or(deadline, |limit| limit.min(deadline)),
            cancelled: if self.is_cancelled {
                &self.work.stop.dropped
            } else {
                &self.work.stop.cancelled
            },
        }
    }

    /// The variables of a step.
    pub fn env_of(&self, this: &This<'_>, state: &State<'_>) -> Pairs {
        let mut env = self.env_with(&this.prepared, state);
        let action = match (&this.step.id, &this.step.action) {
            (Some(id), _) => id.clone(),
            (None, Action::Run { .. }) => "__run".to_owned(),
            (None, Action::Use { action, .. }) => {
                let name = action.to_string();
                format!(
                    "__{}",
                    name.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                )
            }
        };
        set(&mut env, "GITHUB_ACTION", &action);
        env
    }

    /// The variables of a program: those of the job, then what the workflow
    /// says, then what it can't change.
    pub fn env_with(&self, prepared: &Prepared, state: &State<'_>) -> Pairs {
        let mut env = self.env.clone();
        for (name, value) in &prepared.env {
            set(&mut env, name, value);
        }
        self.work.own_env(&mut env);
        set_about(&mut env, state.about());
        if !state.paths().is_empty() {
            let known = env.iter().find(|(name, _)| name == "PATH");
            let known = known.map(|(_, value)| value.clone());
            let all = state.paths().iter().cloned().chain(known);
            let all = all.collect::<Vec<_>>().join(":");
            set(&mut env, "PATH", &all);
        }
        env
    }

    /// Makes the files that a program can write to. Their number is for
    /// [`left`](Self::left).
    pub fn files(&mut self, env: &mut Pairs) -> Result<usize, place::Error> {
        let n = self.programs;
        self.programs += 1;
        for file in FILES {
            let path = self.file(n, file);
            self.work.place.write(&path, b"")?;
            set(env, &format!("GITHUB_{file}"), &path);
        }
        Ok(n)
    }

    fn checkout(&self, this: &This<'_>, state: &State<'_>) -> Result<Left, Stopped> {
        let work = &self.work;
        lock(work.log).say(&state.name(this.step));
        let github = match work.task.contexts.get("github") {
            Some(Value::Object(github)) => Object::clone(github),
            _ => Object::default(),
        };
        let request = Request::new(&this.prepared.with, &github).map_err(Stopped::why)?;
        let of = Of {
            trust: work.task.trust,
            token: &work.task.token,
            github: &github,
        };
        let to = self.directory("work");
        let until = self.until(this.limit);
        let (outputs, line) = work.git.checkout(&request, of, (work.place, &to), until)?;
        lock(work.log).say(&line);
        Ok(Left {
            outputs,
            ..Left::default()
        })
    }

    pub fn mover(&self, limit: Option<Instant>) -> Result<Mover<'_>, Stopped> {
        let store = self.work.store;
        Ok(Mover {
            store: store.ok_or_else(|| Stopped::why("There’s no place for files."))?,
            task: &self.work.task.id,
            place: self.work.place,
            helper: &self.work.helper,
            root: &self.work.root,
            until: self.until(limit),
            patience: Duration::MAX,
        })
    }

    /// The same for a cache, which a job can do without.
    pub fn cache_mover(&self, limit: Option<Instant>) -> Result<Mover<'_>, Stopped> {
        let mover = self.mover(limit)?;
        Ok(Mover {
            patience: PATIENCE,
            ..mover
        })
    }

    fn wish(&self, this: &This<'_>) -> Result<Wish, Stopped> {
        let machine = self.work.machine;
        let system = format!("{}-{}", machine.os, machine.arch);
        self.cache_mover(this.limit)?
            .wish(&this.prepared.with, &system)
    }

    /// Fetches an entry of the cache, and sees to it that there's one the
    /// next time if this step `saves` as well.
    fn restore_cache(
        &mut self,
        this: &This<'_>,
        state: &State<'_>,
        saves: bool,
    ) -> Result<Left, Stopped> {
        self.start_group(state, this);
        let wish = self.wish(this)?;
        let restored = self
            .cache_mover(this.limit)?
            .restore(&wish, &this.prepared.with)?;
        lock(self.work.log).say(&restored.line);
        if saves && !restored.is_exact {
            self.posts.push(Post::Cache(wish));
        }
        Ok(Left {
            outputs: restored.outputs,
            ..Left::default()
        })
    }

    fn save_cache(&self, this: &This<'_>, state: &State<'_>) -> Result<Left, Stopped> {
        self.start_group(state, this);
        let wish = self.wish(this)?;
        let line = self.cache_mover(this.limit)?.save(&wish)?;
        lock(self.work.log).say(&line);
        Ok(Left::default())
    }

    fn upload(&self, this: &This<'_>, state: &State<'_>) -> Result<Left, Stopped> {
        self.start_group(state, this);
        let (mut outputs, line) = self.mover(this.limit)?.upload(&this.prepared.with)?;
        lock(self.work.log).say(&line);
        if !outputs.is_empty() {
            let known = |name| field(self.work.task, name).map(|value| value.to_text().to_string());
            let [server, repository, run] = ["server_url", "repository", "run_number"]
                .map(|name| known(name).unwrap_or_default());
            let url = format!("{server}/{repository}/runs/{run}");
            outputs.push(("artifact-url".to_owned(), url));
        }
        Ok(Left {
            outputs,
            ..Left::default()
        })
    }

    fn download(&self, this: &This<'_>, state: &State<'_>) -> Result<Left, Stopped> {
        self.start_group(state, this);
        let (outputs, lines) = self.mover(this.limit)?.download(&this.prepared.with)?;
        for line in lines {
            lock(self.work.log).say(&line);
        }
        Ok(Left {
            outputs,
            ..Left::default()
        })
    }

    /// What a step has written to its files.
    pub fn left(&self, n: usize) -> Result<Result<Left, String>, place::Error> {
        let read = |file: &str, most| -> Result<Result<String, String>, place::Error> {
            let (content, is_whole) = match self.work.place.read(&self.file(n, file), most) {
                Ok(read) => read,
                Err(place::Error::Said(why)) => return Ok(Err(why)),
                Err(gone) => return Err(gone),
            };
            if !is_whole {
                let why = format!("The step wrote more than {most} bytes to `$GITHUB_{file}`.");
                return Ok(Err(why));
            }
            let text = String::from_utf8(content);
            Ok(text.map_err(|_| format!("`$GITHUB_{file}` isn’t UTF-8.")))
        };
        let outputs = read("OUTPUT", self.work.task.limits.output_bytes)?;
        let env = read("ENV", MOST_ENV)?;
        let path = read("PATH", MOST_ENV)?;
        let saved = read("STATE", MOST_ENV)?;
        let summary = self.file(n, "STEP_SUMMARY");
        let (summary, _) = match self.work.place.read(&summary, 1) {
            Err(place::Error::Gone) => return Err(place::Error::Gone),
            other => other.unwrap_or_default(),
        };
        if !summary.is_empty() {
            lock(self.work.log).say("Slath doesn’t show `$GITHUB_STEP_SUMMARY` yet.");
        }
        Ok((|| {
            let named = |file: &str, e: String| format!("`$GITHUB_{file}`, {e}");
            let left = Left {
                outputs: values(&outputs?).map_err(|e| named("OUTPUT", e))?,
                env: values(&env?).map_err(|e| named("ENV", e))?,
                paths: paths(&path?),
                saved: values(&saved?).map_err(|e| named("STATE", e))?,
            };
            let mut names = left.env.iter().map(|(name, _)| name);
            match names.find_map(|name| why_not_variable(name)) {
                Some(why) => Err(named("ENV", why)),
                None => Ok(left),
            }
        })())
    }

    pub fn directory(&self, name: &str) -> String {
        self.work.directory(name)
    }

    fn file(&self, n: usize, name: &str) -> String {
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

pub(crate) fn set(env: &mut Pairs, name: &str, value: &str) {
    match env.iter_mut().find(|(known, _)| known == name) {
        Some((_, known)) => value.clone_into(known),
        None => env.push((name.to_owned(), value.to_owned())),
    }
}

/// Tells a program which action it belongs to.
pub(crate) fn set_about(env: &mut Pairs, about: &Pairs) {
    for (name, value) in about {
        set(env, &format!("GITHUB_{}", name.to_ascii_uppercase()), value);
    }
}
