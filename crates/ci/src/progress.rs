// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How a run goes on: which of its jobs are for runners now, which are
//! skipped, and which can't run.

use std::collections::HashSet;

use slath_runner_protocol::{Job as Payload, Step};
use slath_workflow::Workflow;
use slath_workflow::expr::{Error, Object};
use slath_workflow::job::{Job, MAX_JOBS};
use slath_workflow::plan::{Finished, Outcome, Plan, PlannedJob, RunState};
use slath_workflow::settings::Permissions;

use crate::context::job_context;

/// How far a run is.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// The jobs of the file that have finished, and what expressions read.
    pub state: RunState,
    /// The IDs of those that runners have or will get.
    pub queued: HashSet<String>,
    /// What the run's jobs for runners are called.
    pub names: HashSet<String>,
    /// The names of their statuses.
    pub contexts: HashSet<String>,
}

/// The most characters of a step's name that the page shows.
const MAX_STEP_NAME: usize = 200;

/// How long a job may take that doesn't say so itself, as on GitHub.
pub const TIMEOUT_MINUTES: u32 = 360;

/// Why a job of the file doesn't run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// Its `if` doesn't hold.
    Condition,
    /// It has no `if`, and a job that it needs was skipped.
    Before,
    /// A job before it failed or was cancelled.
    Failure,
}

/// What becomes of a job of the file once all it needs has finished.
#[derive(Debug, Clone)]
pub enum Next {
    Queue {
        /// More than one only with a matrix.
        jobs: Vec<QueuedJob>,
        fail_fast: bool,
        max_parallel: Option<u32>,
    },
    /// Its `if` doesn't hold, or by default something before it failed.
    Skip {
        /// The names of the statuses that say so, as far as they're known.
        contexts: Vec<String>,
        why: Skipped,
    },
    /// The run is cancelled, and the job doesn't run in spite of that.
    Cancel,
    /// One of its settings can't be computed. It counts as failed.
    Fail {
        /// The name of the status that says so.
        context: String,
        why: String,
    },
}

/// A job for a runner.
#[derive(Debug, Clone)]
pub struct QueuedJob {
    /// The name of its status.
    pub context: String,
    pub planned: PlannedJob,
    /// What the log and the page call its steps, each on one line.
    pub step_names: Vec<String>,
    /// What its token may do.
    pub permissions: Permissions,
    /// What its runner gets, without the token and secrets.
    pub payload: Payload,
}

impl Progress {
    /// Decides about every job that's ready, also about those that become
    /// ready because others are skipped, until the run has to wait for
    /// runners or is done. `name` is what statuses call the workflow.
    pub fn advance(&mut self, workflow: &Workflow, name: &str) -> Vec<(String, Next)> {
        let mut decided = Vec::new();
        loop {
            let is_queued = |job: &&Job| self.queued.contains(&job.id);
            let ready = workflow.ready(&self.state).filter(|job| !is_queued(job));
            let ready: Vec<&Job> = ready.collect();
            if ready.is_empty() {
                return decided;
            }
            // Each of them is queued or finished afterwards, so this ends.
            for job in ready {
                let next = self.decide(workflow, job, name);
                // Its ID is what branch rules know if it has no name.
                let next = next.unwrap_or_else(|error| Next::Fail {
                    context: job_context(name, &job.id, &mut self.contexts),
                    why: error.message,
                });
                let outcome = match &next {
                    Next::Queue { .. } => None,
                    Next::Skip { .. } => Some(Outcome::Skipped),
                    Next::Cancel => Some(Outcome::Cancelled),
                    Next::Fail { .. } => Some(Outcome::Failure),
                };
                if let Some(outcome) = outcome {
                    let outputs = Object::default();
                    let finished = Finished { outcome, outputs };
                    self.state.finished.insert(job.id.clone(), finished);
                } else {
                    self.queued.insert(job.id.clone());
                }
                decided.push((job.id.clone(), next));
            }
        }
    }

    pub(crate) fn decide(
        &mut self,
        workflow: &Workflow,
        job: &Job,
        name: &str,
    ) -> Result<Next, Error> {
        // Names of a job that fails in the end stay free for others.
        let mut names = self.names.clone();
        let (planned, fail_fast, max_parallel) =
            match workflow.plan(job, &self.state, &mut names)? {
                Plan::Skip if self.state.is_cancelled => return Ok(Next::Cancel),
                Plan::Skip => {
                    let why = if !workflow.is_well_before(job, &self.state) {
                        Skipped::Failure
                    } else if job.condition.is_some() {
                        Skipped::Condition
                    } else {
                        Skipped::Before
                    };
                    let contexts = self.skipped(workflow, job, name);
                    return Ok(Next::Skip { contexts, why });
                }
                Plan::Run {
                    jobs,
                    fail_fast,
                    max_parallel,
                } => (jobs, fail_fast, max_parallel),
            };
        if names.len() > MAX_JOBS {
            let message = format!("the run would have more than {MAX_JOBS} jobs");
            return Err(Error::evaluation(message));
        }
        self.names = names;
        let jobs = planned.into_iter().map(|planned| {
            let payload = Payload::new(workflow, job, &planned);
            QueuedJob {
                context: job_context(name, &planned.name, &mut self.contexts),
                permissions: job.permissions.or(workflow.permissions).unwrap_or_default(),
                step_names: step_names(&planned, &payload),
                payload,
                planned,
            }
        });
        Ok(Next::Queue {
            jobs: jobs.collect(),
            fail_fast,
            max_parallel,
        })
    }

    /// The names of the statuses of a job that's skipped. `name` is what
    /// statuses call the workflow.
    pub fn skipped(&mut self, workflow: &Workflow, job: &Job, name: &str) -> Vec<String> {
        let names = workflow.skipped_names(job, &self.state, &mut self.names);
        let context = |job: String| job_context(name, &job, &mut self.contexts);
        names.into_iter().map(context).collect()
    }

    /// How the run ended, or nothing while a job hasn't finished.
    pub fn outcome(&self, workflow: &Workflow) -> Option<Outcome> {
        let outcomes: Option<Vec<Outcome>> = workflow
            .jobs
            .iter()
            .map(|job| self.state.finished.get(&job.id).map(|f| f.outcome))
            .collect();
        let outcomes = outcomes?;
        Some(if self.state.is_cancelled {
            Outcome::Cancelled
        } else if outcomes.contains(&Outcome::Failure) {
            Outcome::Failure
        } else if outcomes.contains(&Outcome::Cancelled) {
            Outcome::Cancelled
        } else {
            Outcome::Success
        })
    }
}

/// A step without a name that can be told is called what it runs. The first
/// line of a script can be long.
fn step_names(planned: &PlannedJob, payload: &Payload) -> Vec<String> {
    let steps = planned.step_names.iter().zip(&payload.steps);
    let name = |(name, step): (&Option<String>, &Step)| {
        name.clone().unwrap_or_else(|| {
            let title = step.title().replace(char::is_control, " ");
            title.chars().take(MAX_STEP_NAME).collect()
        })
    };
    steps.map(name).collect()
}

#[cfg(test)]
mod tests {
    use slath_workflow::{Options, parse};

    use super::*;

    fn workflow(jobs: &str) -> Workflow {
        let parsed = parse(&format!("on: push\njobs:{jobs}"), &Options::default());
        let problems = parsed.problems;
        parsed.workflow.unwrap_or_else(|| panic!("{problems:?}"))
    }

    fn advance(progress: &mut Progress, workflow: &Workflow) -> Vec<String> {
        let decided = progress.advance(workflow, "CI");
        let text = decided.into_iter().map(|(id, next)| match next {
            Next::Queue { jobs, .. } => {
                let contexts: Vec<_> = jobs.into_iter().map(|job| job.context).collect();
                contexts.join(" | ")
            }
            Next::Skip { .. } => format!("-{id}"),
            Next::Cancel => format!("x{id}"),
            Next::Fail { context, why } => format!("!{id}: {context}: {why}"),
        });
        text.collect()
    }

    #[test]
    fn conf_ci_13_a_skipped_job_says_what_it_would_have_been_called() {
        let workflow = workflow(
            "
  build: {runs-on: x, steps: [{run: x}]}
  test: {needs: build, runs-on: x, strategy: {matrix: {os: [a, b]}}, steps: [{run: x}]}
  never: {if: github.ref == 'x', name: 'Never ${{ github.ref }}', runs-on: x, steps: [{run: x}]}
  told: {needs: build, runs-on: x, steps: [{run: x}],
    strategy: {matrix: {n: \"${{ fromJSON(needs.build.outputs.n) }}\"}}}
  named: {needs: build, name: 'For ${{ needs.build.outputs.n }}', runs-on: x, steps: [{run: x}]}
  after: {needs: [never], runs-on: x, steps: [{run: x}]}",
        );
        let shown = |decided: Vec<(String, Next)>| -> Vec<String> {
            let skipped = decided.into_iter().filter_map(|(id, next)| match next {
                Next::Skip { contexts, why } => {
                    Some(format!("{id} {why:?}: {}", contexts.join(", ")))
                }
                _ => None,
            });
            skipped.collect()
        };
        let mut run = Progress::default();
        let first = shown(run.advance(&workflow, "CI"));
        assert_eq!(
            first,
            ["never Condition: ci/CI/Never", "after Before: ci/CI/after"]
        );
        // Nobody can say what depends on a job that failed.
        finish(&mut run, "build", Outcome::Failure);
        let expected = [
            "test Failure: ci/CI/test a, ci/CI/test b",
            "told Failure: ",
            "named Failure: ci/CI/For",
        ];
        assert_eq!(shown(run.advance(&workflow, "CI")), expected);

        // A workflow that doesn't start at all: no job has finished.
        let mut none = Progress::default();
        let names = workflow
            .jobs
            .iter()
            .map(|job| none.skipped(&workflow, job, "CI"));
        let names: Vec<String> = names.map(|names| names.join(", ")).collect();
        let expected = [
            "ci/CI/build",
            "ci/CI/test a, ci/CI/test b",
            "ci/CI/Never",
            "",
            "",
            "ci/CI/after",
        ];
        assert_eq!(names, expected);
    }

    fn finish(progress: &mut Progress, job: &str, outcome: Outcome) {
        let outputs = Object::default();
        let finished = Finished { outcome, outputs };
        progress.state.finished.insert(job.to_owned(), finished);
    }

    const DIAMOND: &str = "
  build: {runs-on: x, steps: [{run: x}]}
  test:
    needs: build
    strategy: {matrix: {os: [a, b]}}
    runs-on: x
    steps: [{run: x}]
  extra: {needs: build, if: \"github.ref == 'x'\", runs-on: x, steps: [{run: x}]}
  after: {needs: extra, runs-on: x, steps: [{run: x}]}
  report: {needs: [test, after], if: always(), runs-on: x, steps: [{run: x}]}
";

    #[test]
    fn conf_ci_01_a_run_goes_on_until_it_waits_for_runners() {
        let workflow = workflow(DIAMOND);
        let mut run = Progress::default();
        assert_eq!(advance(&mut run, &workflow), ["ci/CI/build"]);
        // Asking again, for example after a restart, queues nothing twice.
        assert!(advance(&mut run, &workflow).is_empty());

        finish(&mut run, "build", Outcome::Success);
        // `after` only has to wait for a job that's skipped.
        let tests = "ci/CI/test a | ci/CI/test b";
        assert_eq!(advance(&mut run, &workflow), [tests, "-extra", "-after"]);
        assert_eq!(run.outcome(&workflow), None);

        finish(&mut run, "test", Outcome::Failure);
        assert_eq!(advance(&mut run, &workflow), ["ci/CI/report"]);
        finish(&mut run, "report", Outcome::Success);
        assert!(advance(&mut run, &workflow).is_empty());
        assert_eq!(run.outcome(&workflow), Some(Outcome::Failure));
    }

    #[test]
    fn a_job_that_cannot_be_planned_fails_alone() {
        let workflow = workflow(
            "
  a: {runs-on: \"${{ fromJSON('{') }}\", steps: [{run: x}]}
  b: {needs: a, runs-on: x, steps: [{run: x}]}
  c: {runs-on: x, steps: [{run: x}]}
",
        );
        let mut run = Progress::default();
        let [a, c, b] = &advance(&mut run, &workflow)[..] else {
            panic!("not three jobs")
        };
        assert!(a.starts_with("!a: ci/CI/a: `runs-on`: fromJSON"), "{a}");
        assert_eq!((c.as_str(), b.as_str()), ("ci/CI/c", "-b"));
        finish(&mut run, "c", Outcome::Success);
        assert_eq!(run.outcome(&workflow), Some(Outcome::Failure));
    }

    /// Each matrix alone is within the limit.
    #[test]
    fn conf_ci_01_what_a_cancelled_run_leaves_out_is_cancelled() {
        let workflow = workflow(
            "
  a: {runs-on: x, steps: [{run: x}]}
  b: {needs: a, runs-on: x, steps: [{run: x}]}
  c: {needs: b, if: always(), runs-on: x, steps: [{run: x}]}
",
        );
        let mut run = Progress::default();
        assert_eq!(advance(&mut run, &workflow), ["ci/CI/a"]);
        run.state.is_cancelled = true;
        finish(&mut run, "a", Outcome::Cancelled);
        assert_eq!(advance(&mut run, &workflow), ["xb", "ci/CI/c"]);
        finish(&mut run, "c", Outcome::Success);
        assert_eq!(run.outcome(&workflow), Some(Outcome::Cancelled));
    }

    #[test]
    fn a_run_has_a_limited_number_of_jobs() {
        let list: Vec<String> = (0..200).map(|n| n.to_string()).collect();
        let job = |id| {
            let list = list.join(",");
            format!(
                "\n  {id}: {{strategy: {{matrix: {{n: [{list}]}}}}, runs-on: x, steps: [{{run: x}}]}}"
            )
        };
        let workflow = workflow(&format!("{}{}\n", job("a"), job("b")));
        let mut run = Progress::default();
        let decided = run.advance(&workflow, "CI");
        let [
            (_, Next::Queue { jobs, .. }),
            (_, Next::Fail { context, why }),
        ] = &decided[..]
        else {
            panic!("not one of each")
        };
        assert_eq!(
            (jobs.len(), run.names.len(), run.contexts.len()),
            (200, 200, 201)
        );
        assert_eq!(context, "ci/CI/b");
        assert_eq!(why, "the run would have more than 256 jobs");
    }

    #[test]
    fn a_run_ends_as_its_worst_job() {
        let workflow = workflow(
            "
  a: {runs-on: x, steps: [{run: x}]}
  b: {runs-on: x, steps: [{run: x}]}
",
        );
        use Outcome::{Cancelled, Failure, Skipped, Success};
        for (a, b, all) in [
            (Success, Success, Success),
            (Success, Skipped, Success),
            (Success, Cancelled, Cancelled),
            (Cancelled, Failure, Failure),
        ] {
            let mut run = Progress::default();
            finish(&mut run, "a", a);
            assert_eq!(run.outcome(&workflow), None);
            finish(&mut run, "b", b);
            assert_eq!(run.outcome(&workflow), Some(all));
            run.state.is_cancelled = true;
            assert_eq!(run.outcome(&workflow), Some(Cancelled));
        }
    }
}
