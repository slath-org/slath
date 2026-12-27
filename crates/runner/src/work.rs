// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The runner at work: it asks for jobs, runs them side by side, and
//! reports what they do.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slath_runner_protocol::report::{End, JobResult, Then};
use slath_runner_protocol::{About, Mode, Task};

use crate::client::{self, Server};
use crate::git::Git;
use crate::job::{self, Way};
use crate::log::Log;
use crate::steps::{Machine, SharedLog, Stop, lock};
use crate::store::Store;

/// How often news of a job is sent.
const NEWS: Duration = Duration::from_secs(1);
/// How often a report is sent if there's no news. The server gives up a job
/// it hears nothing of for two minutes.
const QUIET: Duration = Duration::from_secs(15);
/// The longest pause after the server couldn't be reached.
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// How long the end of a job is still offered to a server that's away, and
/// how long if the runner is to stop.
const LATE: Duration = Duration::from_secs(15 * 60);
const LATE_AT_STOP: Duration = Duration::from_secs(10);

/// Everything that the runner needs to work.
#[derive(Debug, Clone)]
pub struct Runner {
    pub server: Server,
    pub mode: Mode,
    pub way: Way,
    pub machine: Machine,
    pub git: Git,
    /// It takes one job and is gone.
    pub is_ephemeral: bool,
    /// What it tells the server about this machine.
    pub about: About,
}

pub enum Event {
    /// The machine's owner wants it to stop.
    Stop,
    Offer(Box<Result<Option<Task>, client::Error>>),
    /// A job is over.
    Done(String),
}

impl Runner {
    /// Works until it's told to stop, which comes as an event, or until the
    /// server doesn't know it anymore.
    pub fn run(self, sender: &Sender<Event>, events: &Receiver<Event>) -> Result<(), String> {
        self.way.clean()?;
        self.git.clean().map_err(|e| e.to_string())?;
        let runner = Arc::new(self);
        let (ask, asked) = channel::<u32>();
        {
            // Asking takes a while if there's nothing to do.
            let (runner, sender) = (runner.clone(), sender.clone());
            thread::spawn(move || {
                let mut is_known = false;
                for free in asked {
                    if !is_known {
                        // Nothing depends on it. An older server refuses it.
                        let told = runner.server.introduce(&runner.about);
                        is_known = !told.is_err_and(|e| e.may_pass());
                    }
                    let offer = runner.server.next_task(free);
                    if sender.send(Event::Offer(Box::new(offer))).is_err() {
                        break;
                    }
                }
            });
        }
        let mut running: HashMap<String, Arc<Stop>> = HashMap::new();
        let mut is_asking = false;
        // Why it stops, if it does.
        let mut end: Option<Result<(), String>> = None;
        let mut pause = Pause::default();
        loop {
            if running.is_empty()
                && let Some(end) = end
            {
                return end;
            }
            let count = u32::try_from(running.len()).unwrap_or(u32::MAX);
            let free = runner.about.jobs.saturating_sub(count);
            if end.is_none() && !is_asking && free > 0 && pause.is_over() {
                if runner.way.is_full() {
                    // It would fail one job after the other.
                    tracing::warn!("almost no space is left, so it takes no jobs");
                    pause.longer();
                } else {
                    is_asking = ask.send(free).is_ok();
                }
            }
            let event = match events.recv_timeout(pause.left().unwrap_or(QUIET)) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => Event::Stop,
            };
            match event {
                Event::Stop => {
                    tracing::info!(jobs = running.len(), "stopping");
                    end.get_or_insert(Ok(()));
                    running.values().for_each(|stop| stop.give_up());
                }
                Event::Done(id) => {
                    running.remove(&id);
                    if runner.is_ephemeral {
                        end.get_or_insert(Ok(()));
                    }
                }
                Event::Offer(offer) => {
                    is_asking = false;
                    match *offer {
                        Ok(None) => pause = Pause::default(),
                        Ok(Some(task)) => {
                            pause = Pause::default();
                            if end.is_some() {
                                // Nothing of it has started, so the server
                                // gives it to another one.
                                tracing::info!(task = task.id, "stopping, so it isn't started");
                                continue;
                            }
                            let stop = Arc::new(Stop::default());
                            running.insert(task.id.clone(), stop.clone());
                            if runner.is_ephemeral {
                                // Nothing more, but this one is worked on.
                                pause = Pause::forever();
                            }
                            let (runner, sender) = (runner.clone(), sender.clone());
                            thread::spawn(move || {
                                runner.work_on(&task, &stop);
                                let _ = sender.send(Event::Done(task.id));
                            });
                        }
                        Err(e) if e.may_pass() => {
                            tracing::warn!("{e}");
                            pause.longer();
                        }
                        Err(e) => {
                            end.get_or_insert(Err(e.to_string()));
                            running.values().for_each(|stop| stop.give_up());
                        }
                    }
                }
            }
        }
    }

    /// Runs one job and reports it.
    fn work_on(&self, task: &Task, stop: &Stop) {
        tracing::info!(task = task.id, "starting a job");
        let log: SharedLog = Arc::new(Mutex::new(Log::new(task)));
        let (over, is_over) = channel::<()>();
        thread::scope(|scope| {
            {
                let log = log.clone();
                scope.spawn(move || self.report(task, &log, stop, &is_over));
            }
            let mut end = if self.mode.may_run(task.trust) {
                let store: &dyn Store = &self.server;
                let tools = (&self.machine, &self.git, Some(store));
                job::run(task, &self.way, tools, &log, stop)
            } else {
                // The server never offers it one, so something is wrong.
                failed("this runner has no containers, so it refuses jobs with outside code")
            };
            if stop.is_given_up() {
                end = failed("the runner was stopped");
            }
            tracing::info!(task = task.id, result = ?end.result, "the job is over");
            lock(&log).end(end);
            let _ = over.send(());
            // Those who wait for the result don't wait for this.
            self.way.clear(&task.id);
        });
    }

    /// Sends what's new until the server has everything.
    fn report(&self, task: &Task, log: &SharedLog, stop: &Stop, is_over: &Receiver<()>) {
        let mut last = Instant::now();
        let mut pause = Pause::default();
        let mut ended: Option<Instant> = None;
        loop {
            let report = lock(log).report();
            let has_news =
                !report.rows.is_empty() || !report.steps.is_empty() || report.end.is_some();
            let mut wait = NEWS;
            if has_news || last.elapsed() >= QUIET {
                match self.server.report(&task.id, &report) {
                    Ok(answer) => {
                        last = Instant::now();
                        pause = Pause::default();
                        if let Err(e) = lock(log).answered(&report, &answer) {
                            tracing::error!(task = task.id, "{e}");
                            stop.give_up();
                            return;
                        }
                        match answer.then {
                            Then::Continue => {}
                            Then::Cancel => stop.cancel(),
                            Then::Drop => {
                                stop.give_up();
                                return;
                            }
                        }
                    }
                    Err(e) if e.may_pass() => {
                        tracing::warn!(task = task.id, "{e}");
                        pause.longer();
                        wait = pause.left().unwrap_or(NEWS);
                        let late = if stop.is_given_up() {
                            LATE_AT_STOP
                        } else {
                            LATE
                        };
                        if ended.is_some_and(|ended| ended.elapsed() > late) {
                            tracing::error!(task = task.id, "its end couldn't be reported");
                            return;
                        }
                    }
                    Err(e) => {
                        tracing::error!(task = task.id, "{e}");
                        stop.give_up();
                        return;
                    }
                }
            }
            if lock(log).is_done() {
                return;
            }
            match ended {
                // Rows that didn't fit in go at once.
                Some(_) => thread::sleep(pause.left().unwrap_or_default()),
                None => {
                    if !matches!(is_over.recv_timeout(wait), Err(RecvTimeoutError::Timeout)) {
                        ended = Some(Instant::now());
                    }
                }
            }
        }
    }
}

fn failed(why: &str) -> End {
    End {
        result: JobResult::Error,
        message: Some(why.to_owned()),
        outputs: BTreeMap::new(),
    }
}

/// Time to wait after errors, longer each time.
#[derive(Debug, Default)]
struct Pause {
    count: u32,
    until: Option<Instant>,
}

impl Pause {
    fn forever() -> Self {
        Self {
            count: 0,
            until: Instant::now().checked_add(Duration::from_secs(u64::from(u32::MAX))),
        }
    }

    fn longer(&mut self) {
        let time = Duration::from_millis(500 << self.count.min(6)).min(LONGEST_PAUSE);
        self.count += 1;
        // So that not all runners come back in the same moment.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let part = f64::from(now.unwrap_or_default().subsec_micros() % 100) / 200.0;
        self.until = Instant::now().checked_add(time.mul_f64(1.0 + part));
    }

    fn left(&self) -> Option<Duration> {
        let left = self.until?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    fn is_over(&self) -> bool {
        self.left().is_none()
    }
}
