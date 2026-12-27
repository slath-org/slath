// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A run without a server, such as that of `slath ci run`: which of its
//! jobs can start, and how it goes on after each. What the server keeps in
//! its database is in memory here. The decisions are made by the same code.

use std::collections::BTreeMap;

use slath_runner_protocol::Job as Payload;
use slath_runner_protocol::report::{End, JobResult};
use slath_workflow::Workflow;
use slath_workflow::expr::{Object, Value};
use slath_workflow::job::Job;
use slath_workflow::plan::{Outcome, RunState, needs};

use crate::progress::{Next, Progress, QueuedJob, Skipped};
use crate::settle::{Ended, settle};

/// One workflow on its way.
#[derive(Debug)]
pub struct Run {
    workflow: Workflow,
    name: String,
    progress: Progress,
    /// The jobs for runners, by the job of the file that they're from.
    groups: BTreeMap<String, Group>,
    /// How many jobs for runners there have been.
    count: usize,
}

/// What a job of the file has become; more than one with a matrix.
#[derive(Debug)]
struct Group {
    jobs: Vec<Member>,
    fail_fast: bool,
    max_parallel: Option<u32>,
}

#[derive(Debug)]
struct Member {
    id: usize,
    /// The jobs that share it run one after the other.
    turns: Option<String>,
    continue_on_error: bool,
    state: State,
}

#[derive(Debug)]
enum State {
    Waiting(Box<QueuedJob>),
    Running,
    /// How it ended, and how many of the group ended before.
    Ended(usize, Ended),
}

/// A job that starts.
#[derive(Debug)]
pub struct Started {
    /// Its number in the run.
    pub id: usize,
    pub name: String,
    pub labels: Vec<String>,
    pub timeout_minutes: Option<u32>,
    pub payload: Payload,
    pub step_names: Vec<String>,
    /// What its steps can read.
    pub contexts: BTreeMap<String, Value>,
}

/// A job of the file that nobody runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idle {
    /// Its ID in the file.
    pub job: String,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    Skipped(Skipped),
    Cancelled,
    Failed(String),
}

impl Run {
    /// `name` is what the server would call the workflow, and `contexts`
    /// are those of the run.
    pub fn new(workflow: Workflow, name: String, contexts: BTreeMap<String, Value>) -> Self {
        let state = RunState {
            contexts,
            ..RunState::default()
        };
        Self {
            workflow,
            name,
            progress: Progress {
                state,
                ..Progress::default()
            },
            groups: BTreeMap::new(),
            count: 0,
        }
    }

    /// Decides about every job that has all it needs. Returns those that
    /// don't run.
    pub fn go_on(&mut self) -> Vec<Idle> {
        let mut idle = Vec::new();
        for (job, next) in self.progress.advance(&self.workflow, &self.name) {
            let why = match next {
                Next::Queue {
                    jobs,
                    fail_fast,
                    max_parallel,
                    ..
                } => {
                    let member = |queued: QueuedJob| {
                        self.count += 1;
                        let turns = queued.planned.concurrency.as_ref();
                        Member {
                            id: self.count,
                            turns: turns.map(|group| group.name.clone()),
                            continue_on_error: queued.planned.continue_on_error,
                            state: State::Waiting(Box::new(queued)),
                        }
                    };
                    let jobs = jobs.into_iter().map(member).collect();
                    let group = Group {
                        jobs,
                        fail_fast,
                        max_parallel,
                    };
                    self.groups.insert(job, group);
                    continue;
                }
                Next::Skip { why, .. } => Why::Skipped(why),
                Next::Cancel => Why::Cancelled,
                Next::Fail { why, .. } => Why::Failed(why),
            };
            idle.push(Idle { job, why });
        }
        idle
    }

    /// Takes the next job that can start now, if there's one.
    pub fn start(&mut self) -> Option<Started> {
        let is_running = |job: &&Member| matches!(job.state, State::Running);
        let members = self.groups.values().flat_map(|group| &group.jobs);
        let turns = members
            .filter(is_running)
            .filter_map(|job| job.turns.clone());
        let turns: Vec<String> = turns.collect();
        // In the order of the file.
        for of_file in &self.workflow.jobs {
            let Some(group) = self.groups.get_mut(&of_file.id) else {
                continue;
            };
            let running = group.jobs.iter().filter(is_running).count();
            let running = u32::try_from(running).unwrap_or(u32::MAX);
            if group.max_parallel.is_some_and(|most| running >= most) {
                continue;
            }
            for member in &mut group.jobs {
                if member
                    .turns
                    .as_ref()
                    .is_some_and(|name| turns.contains(name))
                {
                    continue;
                }
                let State::Waiting(queued) = &member.state else {
                    continue;
                };
                let started = Started {
                    id: member.id,
                    name: queued.planned.name.clone(),
                    labels: queued.planned.labels.clone(),
                    timeout_minutes: queued.planned.timeout_minutes,
                    payload: queued.payload.clone(),
                    step_names: queued.step_names.clone(),
                    contexts: contexts(&self.progress.state, of_file, queued),
                };
                member.state = State::Running;
                return Some(started);
            }
        }
        None
    }

    /// Takes in how a job ended. Returns the running ones that have to stop
    /// since it failed. Afterwards the run can [go on](Self::go_on).
    pub fn ended(&mut self, id: usize, end: &End) -> Vec<usize> {
        let is_it = |job: &Member| job.id == id;
        let found = self.groups.iter_mut();
        let mut found = found.filter(|(_, group)| group.jobs.iter().any(is_it));
        let Some((key, group)) = found.next() else {
            return Vec::new();
        };
        let failed = matches!(end.result, JobResult::Failure | JobResult::Error);
        let outputs = end.outputs.iter();
        let outputs = outputs.map(|(name, value)| (name.as_str(), value.as_str().into()));
        group.end(id, end.result, outputs.collect());
        let continues = |job: &Member| job.id == id && job.continue_on_error;
        let mut stopped = Vec::new();
        if failed && group.fail_fast && !group.jobs.iter().any(continues) {
            stopped = group.stop();
        }
        let key = key.clone();
        self.settle(&key);
        stopped
    }

    /// Cancels the run. Returns the running jobs that have to stop. Those
    /// that run in any case can still start.
    pub fn cancel(&mut self) -> Vec<usize> {
        self.progress.state.is_cancelled = true;
        let stopped = self.groups.values_mut().flat_map(Group::stop).collect();
        let keys: Vec<String> = self.groups.keys().cloned().collect();
        for key in keys {
            self.settle(&key);
        }
        stopped
    }

    /// Finishes a job of the file once all that it has become is over.
    fn settle(&mut self, key: &str) {
        if self.progress.state.finished.contains_key(key) {
            return;
        }
        let Some(group) = self.groups.get(key) else {
            return;
        };
        let mut ended = Vec::new();
        for member in &group.jobs {
            match &member.state {
                State::Ended(at, how) => ended.push((*at, how.clone())),
                _ => return,
            }
        }
        ended.sort_by_key(|(at, _)| *at);
        let finished = settle(ended.into_iter().map(|(_, how)| how).collect());
        self.progress
            .state
            .finished
            .insert(key.to_owned(), finished);
    }

    /// How the run ended; nothing while it goes on.
    pub fn outcome(&self) -> Option<Outcome> {
        self.progress.outcome(&self.workflow)
    }
}

impl Group {
    fn end(&mut self, id: usize, result: JobResult, outputs: Object) {
        let over = |job: &&Member| matches!(job.state, State::Ended(..));
        let count = self.jobs.iter().filter(over).count();
        let state = match result {
            JobResult::Success => "success",
            JobResult::Failure => "failure",
            JobResult::Cancelled => "cancelled",
            JobResult::Error => "error",
        };
        for job in self.jobs.iter_mut().filter(|job| job.id == id) {
            let how = Ended {
                state: state.to_owned(),
                continue_on_error: job.continue_on_error,
                outputs: outputs.clone(),
            };
            job.state = State::Ended(count, how);
        }
    }

    /// Cancels the jobs that wait. Returns those that run.
    fn stop(&mut self) -> Vec<usize> {
        let (mut waiting, mut running) = (Vec::new(), Vec::new());
        for job in &self.jobs {
            match job.state {
                State::Waiting(_) => waiting.push(job.id),
                State::Running => running.push(job.id),
                State::Ended(..) => {}
            }
        }
        for id in waiting {
            self.end(id, JobResult::Cancelled, Object::default());
        }
        running
    }
}

/// What the expressions of a job's steps can read.
fn contexts(state: &RunState, of_file: &Job, queued: &QueuedJob) -> BTreeMap<String, Value> {
    let mut contexts = state.contexts.clone();
    for name in ["github", "slath"] {
        if let Some(Value::Object(of_run)) = contexts.get(name) {
            let mut of_job = Object::clone(of_run);
            of_job.insert("job", of_file.id.as_str().into());
            contexts.insert(name.to_owned(), of_job.into());
        }
    }
    contexts.insert("needs".to_owned(), needs(of_file, state));
    contexts.insert("matrix".to_owned(), queued.planned.matrix.clone());
    contexts.insert("strategy".to_owned(), queued.planned.strategy.clone());
    contexts
}

/// Leaves only these jobs in a workflow, and those that they need. Returns
/// the names of which there's no job.
pub fn keep(workflow: &mut Workflow, wanted: &[String]) -> Vec<String> {
    let is_there = |id: &&String| workflow.jobs.iter().any(|job| job.id == **id);
    let missing = wanted.iter().filter(|id| !is_there(id)).cloned().collect();
    let mut kept: Vec<String> = wanted.to_vec();
    let mut next = 0;
    while let Some(id) = kept.get(next).cloned() {
        let job = workflow.jobs.iter().find(|job| job.id == id);
        for needed in job.into_iter().flat_map(|job| &job.needs) {
            if !kept.contains(needed) {
                kept.push(needed.clone());
            }
        }
        next += 1;
    }
    workflow.jobs.retain(|job| kept.contains(&job.id));
    missing
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_workflow::{Options, parse};

    use super::*;

    fn workflow(jobs: &str) -> Workflow {
        let parsed = parse(&format!("on: push\njobs:{jobs}"), &Options::default());
        let problems = parsed.problems;
        parsed.workflow.unwrap_or_else(|| panic!("{problems:?}"))
    }

    fn run(jobs: &str) -> Run {
        let github: Object = [("ref_name", "main".into())].into_iter().collect();
        let contexts = [("github".to_owned(), github.into())];
        Run::new(workflow(jobs), "CI".to_owned(), contexts.into())
    }

    fn end(result: JobResult, outputs: &[(&str, &str)]) -> End {
        let outputs = outputs.iter();
        End {
            result,
            message: None,
            outputs: outputs
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }

    /// Goes on, and starts all that can.
    fn start(run: &mut Run) -> (Vec<Started>, Vec<String>) {
        let idle = run.go_on().into_iter();
        let idle = idle.map(|idle| format!("{} {:?}", idle.job, idle.why));
        let idle = idle.collect();
        (std::iter::from_fn(|| run.start()).collect(), idle)
    }

    fn names(started: &[Started]) -> Vec<&str> {
        started.iter().map(|job| job.name.as_str()).collect()
    }

    const X: &str = "runs-on: x, steps: [{run: x}]";

    #[test]
    fn conf_ci_21_results_and_outputs_decide_what_comes_next() {
        let mut run = run(&format!(
            "
  build: {{{X}, outputs: {{list: x}}}}
  test: {{needs: build, {X}, strategy: {{matrix: {{on: '${{{{ fromJSON(needs.build.outputs.list) }}}}'}}}}}}
  report: {{needs: test, if: failure(), {X}}}
  publish: {{needs: test, {X}}}"
        ));
        let (started, idle) = start(&mut run);
        assert_eq!((names(&started), idle.len()), (vec!["build"], 0));
        assert_eq!(run.outcome(), None);
        let outputs = [("list", "[\"a\", \"b\"]")];
        let stop = run.ended(started[0].id, &end(JobResult::Success, &outputs));
        assert!(stop.is_empty());

        let (started, idle) = start(&mut run);
        assert_eq!(names(&started), ["test (a)", "test (b)"]);
        assert!(idle.is_empty());
        let job = serde_json::to_value(&started[1].contexts).unwrap();
        assert_eq!(job["matrix"]["on"], "b");
        assert_eq!(job["needs"]["build"]["result"], "success");
        assert_eq!(job["needs"]["build"]["outputs"]["list"], outputs[0].1);
        assert_eq!(job["github"]["job"], "test");
        assert_eq!(job["github"]["ref_name"], "main");
        assert_eq!(job["strategy"]["job-index"], 1.0);

        // One fails, so the other has to stop.
        let stop = run.ended(started[0].id, &end(JobResult::Failure, &[]));
        assert_eq!(stop, [started[1].id]);
        assert!(start(&mut run).0.is_empty(), "it hasn't ended yet");
        run.ended(started[1].id, &end(JobResult::Cancelled, &[]));
        let (started, idle) = start(&mut run);
        assert_eq!(names(&started), ["report"]);
        assert_eq!(idle, ["publish Skipped(Failure)"]);
        run.ended(started[0].id, &end(JobResult::Success, &[]));
        assert!(start(&mut run).0.is_empty());
        assert_eq!(run.outcome(), Some(Outcome::Failure));
    }

    #[test]
    fn conf_ci_21_a_matrix_keeps_its_limits() {
        let mut run = run(&format!(
            "
  a: {{{X}, strategy: {{max-parallel: 2, matrix: {{n: [1, 2, 3]}}}}}}
  b: {{{X}, concurrency: deploy}}
  c: {{{X}, concurrency: deploy}}"
        ));
        let (started, _) = start(&mut run);
        assert_eq!(names(&started), ["a (1)", "a (2)", "b"]);
        run.ended(started[0].id, &end(JobResult::Success, &[]));
        run.ended(started[2].id, &end(JobResult::Success, &[]));
        let (more, _) = start(&mut run);
        assert_eq!(names(&more), ["a (3)", "c"]);
        // Those that haven't started never do.
        let mut stop = run.cancel();
        stop.sort_unstable();
        assert_eq!(stop, [started[1].id, more[0].id, more[1].id]);
        for id in stop {
            run.ended(id, &end(JobResult::Cancelled, &[]));
        }
        assert_eq!(run.outcome(), Some(Outcome::Cancelled));
    }

    #[test]
    fn conf_ci_21_a_cancelled_run_still_cleans_up() {
        let mut run = run(&format!(
            "
  test: {{{X}, strategy: {{max-parallel: 1, matrix: {{n: [1, 2]}}}}}}
  clean: {{needs: test, if: always(), {X}}}
  after: {{needs: test, {X}}}"
        ));
        let (started, _) = start(&mut run);
        assert_eq!(names(&started), ["test (1)"]);
        assert_eq!(run.cancel(), [started[0].id]);
        run.ended(started[0].id, &end(JobResult::Cancelled, &[]));
        let (started, idle) = start(&mut run);
        assert_eq!(names(&started), ["clean"]);
        assert_eq!(idle, ["after Cancelled"]);
        run.ended(started[0].id, &end(JobResult::Success, &[]));
        assert_eq!(run.outcome(), Some(Outcome::Cancelled));
    }

    #[test]
    fn conf_ci_21_a_job_comes_with_all_it_needs() {
        let jobs = format!(
            "
  a: {{{X}}}
  b: {{needs: a, {X}}}
  c: {{needs: b, {X}}}
  d: {{{X}}}"
        );
        let mut workflow = workflow(&jobs);
        let wanted = ["c".to_owned(), "none".to_owned()];
        assert_eq!(keep(&mut workflow, &wanted), ["none"]);
        let kept: Vec<&str> = workflow.jobs.iter().map(|job| job.id.as_str()).collect();
        assert_eq!(kept, ["a", "b", "c"]);
    }
}
