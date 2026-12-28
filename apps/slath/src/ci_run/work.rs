// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The jobs of a local run at work.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use slath_ci::here::Started;
use slath_ci::preview::JobPreview;
use slath_ci::progress::TIMEOUT_MINUTES;
use slath_runner_lib::git::Git;
use slath_runner_lib::job::{self, Way};
use slath_runner_lib::log::Log;
use slath_runner_lib::steps::{Machine, SharedLog, Stop, lock};
use slath_runner_lib::store::Local;
use slath_runner_protocol::report::{Answer, End, Report, Then};
use slath_runner_protocol::{Identity, Limits, Secret, Task, Trust};
use slath_workflow::Options;
use slath_workflow::plan::Outcome;
use tokio::signal::unix::{SignalKind, signal};

use super::prepare::{Secrets, Workflow};
use super::show::Show;

/// How often a job is asked for news.
const NEWS: Duration = Duration::from_millis(100);

const MIB: u64 = 1024 * 1024;

const NO_IDENTITY: &str = "This job asks for an identity (`id-token: write`). Only a server can give it one, so steps that need it fail here.";

/// Everything that jobs need of this machine.
pub struct Tools {
    /// The ID of this run.
    pub run: String,
    pub way: Way,
    pub machine: Machine,
    pub git: Git,
    /// Of each workflow its own.
    pub stores: Vec<Local>,
    pub secrets: Secrets,
    /// How many jobs run at once.
    pub jobs: usize,
}

enum News {
    /// The person wants it to stop.
    Stop,
    Report(usize, Report),
    Ended(usize, End),
}

struct Running {
    /// Which workflow it's of, and its number there.
    of: (usize, usize),
    stop: Arc<Stop>,
}

/// Runs the workflows. Returns how each ended; none if it was broken off.
pub fn work(
    workflows: &mut [Workflow],
    tools: &Tools,
    show: &mut Show,
) -> Result<Vec<Option<Outcome>>, String> {
    let (sender, news) = channel();
    stop_on_signal(sender.clone())?;
    thread::scope(|scope| {
        let start = |number: usize, of: (usize, usize), task: Task| {
            let stop = Arc::new(Stop::default());
            let (sender, given) = (sender.clone(), stop.clone());
            scope.spawn(move || run(number, &task, tools, &tools.stores[of.0], &given, &sender));
            Running { of, stop }
        };
        go_on(workflows, tools, show, &news, start);
    });
    let outcome = |workflow: &Workflow| workflow.run.outcome();
    Ok(workflows.iter().map(outcome).collect())
}

fn go_on(
    workflows: &mut [Workflow],
    tools: &Tools,
    show: &mut Show,
    news: &Receiver<News>,
    start: impl Fn(usize, (usize, usize), Task) -> Running,
) {
    let mut running: BTreeMap<usize, Running> = BTreeMap::new();
    let (mut count, mut stops) = (0, 0);
    loop {
        for workflow in &mut *workflows {
            for idle in workflow.run.go_on() {
                show.idle(&workflow.preview.name, &idle);
            }
        }
        // After the second time that somebody wants it to stop, nothing
        // starts anymore.
        while running.len() < tools.jobs && stops < 2 {
            let mut all = workflows.iter_mut().enumerate();
            let next = all.find_map(|(at, workflow)| Some((at, workflow.run.start()?)));
            let Some((at, started)) = next else {
                break;
            };
            count += 1;
            show.start(count, &workflows[at].preview.name, &started);
            let of = (at, started.id);
            // Containers are named after it, and other runs have some, too.
            let id = format!("{}-{count}", tools.run);
            let task = task(id, started, &workflows[at], &tools.secrets);
            running.insert(count, start(count, of, task));
        }
        if running.is_empty() {
            return;
        }
        let event = news.recv().unwrap_or(News::Stop);
        let mut to_stop = Vec::new();
        let mut wants_stop = matches!(event, News::Stop);
        match event {
            News::Stop => {}
            News::Report(number, report) => {
                show.report(number, &report);
                // Nobody reads it anymore, as after `| head`.
                wants_stop = show.is_gone() && stops == 0;
            }
            News::Ended(number, end) => {
                show.end(number, &end);
                if let Some(Running { of: (at, id), .. }) = running.remove(&number) {
                    let ids = workflows[at].run.ended(id, &end);
                    to_stop.extend(ids.into_iter().map(|id| (at, id)));
                }
            }
        }
        if wants_stop {
            stops += 1;
            show.stopping(stops > 1);
            for (at, workflow) in workflows.iter_mut().enumerate() {
                to_stop.extend(workflow.run.cancel().into_iter().map(|id| (at, id)));
            }
        }
        for job in running.values() {
            if stops > 1 {
                job.stop.give_up();
            } else if to_stop.contains(&job.of) {
                job.stop.cancel();
            }
        }
    }
}

/// What the server would send to a runner.
fn task(id: String, started: Started, workflow: &Workflow, secrets: &Secrets) -> Task {
    let key = &started.payload.id;
    let jobs = workflow.preview.result.iter().flatten();
    let job = jobs.into_iter().find(|job: &&JobPreview| job.id == *key);
    // Those that it names; all of them if a name is computed.
    let named = job.and_then(|job| job.secrets.as_ref());
    let is_named = |name: &String| named.is_none_or(|named| named.contains(name));
    let minutes = started.timeout_minutes.unwrap_or(TIMEOUT_MINUTES);
    let wants_identity = job.is_some_and(|job| job.permissions.id_token);
    Task {
        id,
        trust: Trust::Trusted,
        secrets: secrets
            .iter()
            .filter(|(name, _)| is_named(name))
            .map(|(name, secret)| (name.clone(), secret.clone()))
            .collect(),
        job: started.payload,
        contexts: started.contexts,
        // There's no server that would take one.
        token: Secret::new(""),
        identity: wants_identity.then(|| Identity::Refused {
            why: NO_IDENTITY.to_owned(),
        }),
        limits: Limits {
            seconds: u64::from(minutes) * 60,
            log_bytes: 64 * MIB,
            output_bytes: MIB,
            report_bytes: MIB,
        },
        script_inputs: Options::default().script_inputs,
    }
}

/// Runs one job and passes on what it says.
fn run(number: usize, task: &Task, tools: &Tools, store: &Local, stop: &Stop, news: &Sender<News>) {
    let log: SharedLog = Arc::new(Mutex::new(Log::new(task)));
    let (over, is_over) = channel::<()>();
    thread::scope(|scope| {
        let of_job = &log;
        scope.spawn(move || pass_on(number, of_job, news, &is_over));
        let tools_of_job = (&tools.machine, &tools.git, Some(store as _));
        let end = job::run(task, &tools.way, tools_of_job, &log, stop);
        lock(&log).end(end);
        drop(over);
    });
    // Those who wait for the result don't wait for this.
    tools.way.clear(&task.id);
}

/// Passes on the news of a job until its end.
fn pass_on(number: usize, log: &SharedLog, news: &Sender<News>, is_over: &Receiver<()>) {
    loop {
        let mut report = lock(log).report();
        let end = report.end.take();
        let is_new = !report.rows.is_empty() || !report.steps.is_empty();
        if !is_new && end.is_none() {
            // It returns at once when the job is over.
            let _ = is_over.recv_timeout(NEWS);
            continue;
        }
        let answer = Answer {
            next_row: report.from + report.rows.len() as u64,
            then: Then::Continue,
        };
        // It only fails if rows were lost, and here none can be.
        let _ = lock(log).answered(&report, &answer);
        let _ = news.send(News::Report(number, report));
        if let Some(end) = end {
            let _ = news.send(News::Ended(number, end));
            return;
        }
    }
}

/// Stops the run on Ctrl+C or when the system asks for it.
fn stop_on_signal(news: Sender<News>) -> Result<(), String> {
    let runtime = crate::output::runtime()?;
    let signals = {
        let _entered = runtime.enter();
        [SignalKind::interrupt(), SignalKind::terminate()].map(signal)
    };
    let [interrupt, terminate] = signals;
    let mut interrupt = interrupt.map_err(|e| e.to_string())?;
    let mut terminate = terminate.map_err(|e| e.to_string())?;
    thread::spawn(move || {
        runtime.block_on(async {
            loop {
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = terminate.recv() => {}
                }
                if news.send(News::Stop).is_err() {
                    break;
                }
            }
        });
    });
    Ok(())
}
