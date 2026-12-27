// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What becomes of a job once the jobs it needs have finished: whether it
//! runs, how often, and with which settings.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::container::not_an_image;
use crate::expr::{Env, Error, Expr, Function, Object, Value};
use crate::image::full_name;
use crate::job::Job;
use crate::matrix::label;
use crate::reader::count;
use crate::settings::Concurrency;
use crate::{Setting, Template, Workflow};

/// How a job ended, as `needs.<id>.result` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
    Cancelled,
    Skipped,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
        }
    }

    /// The outcome with this name. One that isn't known never counts as
    /// passed.
    pub fn parse(name: &str) -> Self {
        let all = [Self::Success, Self::Cancelled, Self::Skipped];
        all.into_iter()
            .find(|outcome| outcome.name() == name)
            .unwrap_or(Self::Failure)
    }
}

/// A job of the workflow that has finished; with a matrix, all its jobs
/// together.
#[derive(Debug, Clone)]
pub struct Finished {
    pub outcome: Outcome,
    pub outputs: Object,
}

/// How far a run is.
#[derive(Debug, Clone, Default)]
pub struct RunState {
    /// The contexts of the whole run by name: `github`, `slath`, `inputs`,
    /// and `vars`.
    pub contexts: BTreeMap<String, Value>,
    /// By the ID of the job.
    pub finished: BTreeMap<String, Finished>,
    /// The IDs of jobs that may be skipped or not, which nobody can know
    /// yet. Only a preview has any.
    pub open: BTreeSet<String>,
    pub is_cancelled: bool,
}

#[derive(Debug, Clone)]
pub enum Plan {
    /// Its `if` doesn't hold, or by default something before it didn't
    /// succeed.
    Skip,
    Run {
        /// More than one only with a matrix.
        jobs: Vec<PlannedJob>,
        /// Whether a failure cancels the others of the matrix.
        fail_fast: bool,
        max_parallel: Option<u32>,
    },
}

/// One job as a runner will get it.
#[derive(Debug, Clone)]
pub struct PlannedJob {
    /// No other job of the run has the same.
    pub name: String,
    /// The labels a runner must have, all of them.
    pub labels: Vec<String>,
    pub timeout_minutes: Option<u32>,
    pub continue_on_error: bool,
    pub concurrency: Option<Group>,
    /// What the steps run in.
    pub image: Option<String>,
    /// The names and images of the services that run. As on GitHub, a
    /// container whose image is computed to nothing is left out.
    pub services: Vec<(String, String)>,
    /// What each step is called. There's nothing for one without a name, or
    /// if only the runner can compute it.
    pub step_names: Vec<Option<String>>,
    /// The contexts `matrix` and `strategy`.
    pub matrix: Value,
    pub strategy: Value,
}

/// The most characters in the name of a group: the database has an index on
/// it.
const MAX_GROUP: usize = 400;

/// The most characters in the name of a job or step. The rest is cut off: a
/// matrix can have many long values, and the database has an index on it.
const MAX_NAME: usize = 200;

/// What the runner makes itself, so nobody knows it before a job starts.
const OF_THE_RUNNER: [&str; 5] = ["env", "job", "runner", "secrets", "steps"];

/// Of the runs or jobs in a group, one runs at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub cancel_in_progress: bool,
}

impl Workflow {
    /// The jobs that haven't finished although all they need has, in the
    /// order of the file.
    pub fn ready<'w>(&'w self, state: &RunState) -> impl Iterator<Item = &'w Job> {
        let is_finished = |id: &String| state.finished.contains_key(id);
        self.jobs
            .iter()
            .filter(move |job| !is_finished(&job.id) && job.needs.iter().all(is_finished))
    }

    /// Decides about a job that's [`ready`](Self::ready). `names` are those
    /// of the run's other jobs, and get the new ones.
    pub fn plan(
        &self,
        job: &Job,
        state: &RunState,
        names: &mut HashSet<String>,
    ) -> Result<Plan, Error> {
        if !self.runs(job, state)? {
            return Ok(Plan::Skip);
        }
        let mut env = self.env(job, state, Outcome::Success);
        let strategy = &job.strategy;
        let fail_fast = env.boolean(&strategy.fail_fast, "fail-fast")?;
        let max_parallel = env.count(strategy.max_parallel.as_ref(), "max-parallel")?;
        let planned = |env: &JobEnv<'_>, suffix: &str| env.planned(job, suffix, names);
        let jobs = env.each(job, (fail_fast, max_parallel), planned)?;
        Ok(Plan::Run {
            jobs,
            fail_fast,
            max_parallel,
        })
    }

    /// Whether a job runs, now that all it needs has finished. Before that,
    /// the error names a job that it depends on.
    pub fn runs(&self, job: &Job, state: &RunState) -> Result<bool, Error> {
        let runs = self.env(job, state, Outcome::Success).holds(job)?;
        // A job that's still open either succeeds or is skipped.
        let is_open = |id: &&String| state.open.contains(*id);
        let before = self.all_before(job);
        let Some(open) = before.iter().find(|id| is_open(id)) else {
            return Ok(runs);
        };
        if self.env(job, state, Outcome::Skipped).holds(job)? == runs {
            return Ok(runs);
        }
        Err(Error::unknown(format!("needs.{open}.result")))
    }

    /// What the jobs would be called that a job doesn't become since it's
    /// skipped, as [`plan`](Self::plan) names them. None if nobody can say:
    /// an expression has an error, or asks for a job that hasn't finished.
    pub fn skipped_names(
        &self,
        job: &Job,
        state: &RunState,
        names: &mut HashSet<String>,
    ) -> Vec<String> {
        let mut env = self.env(job, state, Outcome::Success);
        let mut taken = names.clone();
        let name = |env: &JobEnv<'_>, suffix: &str| Ok(unique(env.name(job, suffix)?, &mut taken));
        // How many run at once isn't part of a sensible name.
        let Ok(found) = env.each(job, (true, None), name) else {
            return Vec::new();
        };
        *names = taken;
        found
    }

    /// Whether everything before a job went well, as far as it ran.
    pub fn is_well_before(&self, job: &Job, state: &RunState) -> bool {
        let before = self.before(job, state, Outcome::Success).into_iter();
        let mut bad = before.filter(|o| !matches!(o, Outcome::Success | Outcome::Skipped));
        bad.next().is_none()
    }

    /// `open` is how those before it end that nobody knows about yet.
    fn env<'a>(&self, job: &Job, state: &'a RunState, open: Outcome) -> JobEnv<'a> {
        JobEnv {
            state,
            before: self.before(job, state, open),
            needs: needs(job, state),
            matrix: Value::Null,
            strategy: Value::Null,
        }
    }

    /// The group that the whole run belongs to, if it has one.
    pub fn group(&self, state: &RunState) -> Result<Option<Group>, Error> {
        let env = JobEnv {
            state,
            before: Vec::new(),
            needs: Value::Null,
            matrix: Value::Null,
            strategy: Value::Null,
        };
        let concurrency = self.concurrency.as_ref();
        concurrency.map(|c| env.group(c)).transpose()
    }

    /// All jobs that a job needs, and that those need.
    fn all_before<'w>(&'w self, job: &'w Job) -> BTreeSet<&'w String> {
        let mut known = BTreeSet::new();
        let mut more: Vec<&String> = job.needs.iter().collect();
        while let Some(id) = more.pop() {
            if known.insert(id) {
                let job = self.jobs.iter().find(|job| job.id == *id);
                more.extend(job.iter().flat_map(|job| &job.needs));
            }
        }
        known
    }

    /// Their outcomes, as far as they have one.
    fn before(&self, job: &Job, state: &RunState, open: Outcome) -> Vec<Outcome> {
        let outcome = |id: &&String| {
            let finished = state.finished.get(*id).map(|job| job.outcome);
            finished.or_else(|| state.open.contains(*id).then_some(open))
        };
        self.all_before(job).iter().filter_map(outcome).collect()
    }
}

/// The `needs` of a job. Asking for one that hasn't finished is an error.
pub fn needs(job: &Job, state: &RunState) -> Value {
    let needed = job.needs.iter().filter_map(|id| {
        let job = state.finished.get(id)?;
        let entries = [
            ("result", job.outcome.name().into()),
            ("outputs", job.outputs.clone().into()),
        ];
        Some((id.as_str(), entries.into_iter().collect::<Object>().into()))
    });
    let known: Object = needed.collect();
    let is_finished = |id: &String| state.finished.contains_key(id);
    if job.needs.iter().all(is_finished) {
        known.into()
    } else {
        known.partly_known("needs").into()
    }
}

fn within(what: &'static str) -> impl Fn(Error) -> Error {
    move |error| Error {
        message: format!("`{what}`: {}", error.message),
        at: None,
        ..error
    }
}

fn problem(what: &'static str, message: &str) -> Error {
    within(what)(Error::evaluation(message))
}

struct JobEnv<'a> {
    state: &'a RunState,
    before: Vec<Outcome>,
    needs: Value,
    matrix: Value,
    strategy: Value,
}

impl Env for JobEnv<'_> {
    fn context(&self, name: &str) -> Value {
        match name {
            "needs" => self.needs.clone(),
            "matrix" => self.matrix.clone(),
            "strategy" => self.strategy.clone(),
            _ => self
                .state
                .contexts
                .get(name)
                .cloned()
                .unwrap_or(Value::Null),
        }
    }

    /// As on GitHub, these look at all jobs before this one, not only at
    /// those it names in `needs`.
    fn call(&self, function: Function, _: &[Value]) -> Result<Value, String> {
        let is_cancelled = self.state.is_cancelled;
        Ok(match function {
            Function::Success => {
                !is_cancelled && self.before.iter().all(|o| *o == Outcome::Success)
            }
            Function::Failure => !is_cancelled && self.before.contains(&Outcome::Failure),
            Function::Cancelled => is_cancelled,
            Function::Always => true,
            _ => return Err(format!("`{}` works only in steps", function.name())),
        }
        .into())
    }
}

impl JobEnv<'_> {
    /// Calls `make` for each combination of the job's matrix, or once
    /// without one, with what expressions can read then and what tells the
    /// combinations apart.
    fn each<T>(
        &mut self,
        job: &Job,
        (fail_fast, max_parallel): (bool, Option<u32>),
        mut make: impl FnMut(&Self, &str) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let combinations = job.strategy.combinations(self);
        let combinations = match combinations.map_err(within("strategy"))? {
            Some(found) => found.into_iter().map(Some).collect(),
            None => vec![None],
        };
        let total = combinations.len();
        let mut made = Vec::with_capacity(total);
        for (index, combination) in combinations.into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)] // at most 256
            let number = |n: usize| Value::Number(n as f64);
            let parallel = max_parallel.map_or(number(total), |n| f64::from(n).into());
            let entries = [
                ("fail-fast", fail_fast.into()),
                ("job-index", number(index)),
                ("job-total", number(total)),
                ("max-parallel", parallel),
            ];
            self.strategy = entries.into_iter().collect::<Object>().into();
            let suffix = combination.as_ref().map(label).unwrap_or_default();
            self.matrix = combination.map_or(Value::Null, Value::from);
            made.push(make(self, &suffix)?);
        }
        Ok(made)
    }

    fn holds(&self, job: &Job) -> Result<bool, Error> {
        let succeeded = || {
            self.call(Function::Success, &[])
                .is_ok_and(|v| v.is_truthy())
        };
        match &job.condition {
            Some(condition) if condition.checks_status || succeeded() => {
                let value = condition.expr.evaluate(self).map_err(within("if"))?;
                Ok(value.is_truthy())
            }
            Some(_) => Ok(false),
            None => Ok(succeeded()),
        }
    }

    fn planned(
        &self,
        job: &Job,
        suffix: &str,
        names: &mut HashSet<String>,
    ) -> Result<PlannedJob, Error> {
        let mut labels = Vec::new();
        for label in &job.runs_on {
            // An expression may give a list of labels.
            match label.evaluate(self).map_err(within("runs-on"))? {
                Value::Array(items) => labels.extend(items.iter().map(Value::to_text)),
                value => labels.push(value.to_text()),
            }
        }
        if labels.is_empty() || labels.iter().any(|label| label.trim().is_empty()) {
            return Err(problem("runs-on", "a label is empty"));
        }
        let concurrency = job
            .concurrency
            .as_ref()
            .map(|c| self.group(c))
            .transpose()?;
        let mut services = Vec::new();
        for (name, service) in &job.services {
            let image = self.image(&service.image, "services")?;
            services.extend(image.map(|image| (name.clone(), image)));
        }
        let is_tolerated = job.continue_on_error.as_ref();
        Ok(PlannedJob {
            name: unique(self.name(job, suffix)?, names),
            labels: labels.iter().map(ToString::to_string).collect(),
            timeout_minutes: self.count(job.timeout_minutes.as_ref(), "timeout-minutes")?,
            continue_on_error: is_tolerated
                .map_or(Ok(false), |s| self.boolean(s, "continue-on-error"))?,
            concurrency,
            image: match &job.container {
                Some(container) => self.image(&container.image, "container")?,
                None => None,
            },
            services,
            step_names: job
                .steps
                .iter()
                .map(|step| self.step_name(step.name.as_ref()?))
                .collect(),
            matrix: self.matrix.clone(),
            strategy: self.strategy.clone(),
        })
    }

    /// The values of the matrix belong to the name, unless it's made of
    /// expressions and so can name what matters itself.
    fn name(&self, job: &Job, suffix: &str) -> Result<String, Error> {
        let (name, is_fixed) = match &job.name {
            Some(name) => (self.text(name, "name")?, name.fixed().is_some()),
            None => (String::new(), true),
        };
        let name = if name.is_empty() { &job.id } else { &name };
        Ok(short(if is_fixed && !suffix.is_empty() {
            format!("{name} ({suffix})")
        } else {
            name.clone()
        }))
    }

    /// Nothing if it can't be computed here: a name is no reason not to run
    /// a job.
    fn step_name(&self, name: &Template) -> Option<String> {
        let mut is_known = true;
        for expr in name.expressions() {
            expr.walk(&mut |part| match part {
                Expr::Context(of) => is_known &= !OF_THE_RUNNER.contains(&of.as_str()),
                Expr::Call(Function::HashFiles, _) => is_known = false,
                _ => {}
            });
        }
        let name = is_known.then(|| self.text(name, "name").ok()).flatten()?;
        (!name.is_empty()).then(|| short(name))
    }

    fn group(&self, concurrency: &Concurrency) -> Result<Group, Error> {
        // As on GitHub, `Prod` and `prod` are the same group.
        let name = self.text(&concurrency.group, "concurrency")?.to_lowercase();
        if name.is_empty() {
            return Err(problem("concurrency", "the group is empty"));
        }
        if name.chars().count() > MAX_GROUP {
            let message = format!("the group is longer than {MAX_GROUP} characters");
            return Err(problem("concurrency", &message));
        }
        let cancel = &concurrency.cancel_in_progress;
        Ok(Group {
            name,
            cancel_in_progress: self.boolean(cancel, "cancel-in-progress")?,
        })
    }

    fn image(&self, template: &Template, what: &'static str) -> Result<Option<String>, Error> {
        let name = self.text(template, what)?;
        if name.is_empty() {
            return Ok(None);
        }
        if full_name(&name).is_none() {
            return Err(problem(what, &not_an_image(&name)));
        }
        Ok(Some(name))
    }

    /// Text on one line.
    fn text(&self, template: &Template, what: &'static str) -> Result<String, Error> {
        let value = template.evaluate(self).map_err(within(what))?;
        let text = value.to_text().replace(char::is_control, " ");
        Ok(text.trim().to_owned())
    }

    fn boolean(&self, setting: &Setting<bool>, what: &'static str) -> Result<bool, Error> {
        match setting {
            Setting::Fixed(value) => Ok(*value),
            Setting::Computed(text) => match text.evaluate(self).map_err(within(what))? {
                Value::Bool(value) => Ok(value),
                _ => Err(problem(what, "must be `true` or `false`")),
            },
        }
    }

    fn count(
        &self,
        setting: Option<&Setting<u32>>,
        what: &'static str,
    ) -> Result<Option<u32>, Error> {
        match setting {
            None => Ok(None),
            Some(Setting::Fixed(value)) => Ok(Some(*value)),
            Some(Setting::Computed(text)) => {
                let value = text.evaluate(self).map_err(within(what))?;
                let number = count(value.to_number());
                let number =
                    number.ok_or_else(|| problem(what, "must be a whole number from 1"))?;
                Ok(Some(number))
            }
        }
    }
}

fn short(mut name: String) -> String {
    if let Some((end, _)) = name.char_indices().nth(MAX_NAME) {
        name.truncate(end);
        name.push('\u{2026}');
    }
    name
}

/// Each job reports under its name, so with the same name one could hide
/// the failure of another.
fn unique(name: String, names: &mut HashSet<String>) -> String {
    let mut candidate = name.clone();
    let mut number = 1;
    while !names.insert(candidate.clone()) {
        number += 1;
        candidate = format!("{name} #{number}");
    }
    candidate
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{Options, parse};

    fn workflow(jobs: &str) -> Workflow {
        let parsed = parse(&format!("on: push\njobs:\n{jobs}"), &Options::default());
        assert!(parsed.workflow.is_some(), "{:?}", parsed.problems);
        parsed.workflow.unwrap()
    }

    fn value(json: &str) -> Value {
        serde_json::from_str(json).unwrap()
    }

    /// Runs all jobs, with these outcomes instead of success, and lists
    /// what each round started or skipped.
    fn rounds(jobs: &str, outcomes: &[(&str, Outcome)], state: RunState) -> Vec<String> {
        let (workflow, mut state) = (workflow(jobs), state);
        let mut names = HashSet::new();
        let mut rounds = Vec::new();
        loop {
            let mut round = Vec::new();
            let mut finished = Vec::new();
            for job in workflow.ready(&state) {
                let outcome = match workflow.plan(job, &state, &mut names).unwrap() {
                    Plan::Skip => {
                        round.push(format!("-{}", job.id));
                        Outcome::Skipped
                    }
                    Plan::Run { jobs, .. } => {
                        round.extend(jobs.into_iter().map(|job| job.name));
                        let known = outcomes.iter().find(|(id, _)| *id == job.id);
                        known.map_or(Outcome::Success, |(_, outcome)| *outcome)
                    }
                };
                let outputs = [("id", job.id.as_str().into())].into_iter().collect();
                finished.push((job.id.clone(), Finished { outcome, outputs }));
            }
            if finished.is_empty() {
                return rounds;
            }
            state.finished.extend(finished);
            rounds.push(round.join(" | "));
        }
    }

    const DIAMOND: &str = "
  build: {runs-on: x, steps: [{run: x}]}
  test:
    needs: build
    strategy: {matrix: {os: [a, b], v: [1, 2], exclude: [{os: b, v: 1}]}}
    runs-on: '${{ matrix.os }}'
    steps: [{run: x}]
  lint: {needs: build, if: \"needs.build.outputs.id == 'build'\", runs-on: x, steps: [{run: x}]}
  extra: {needs: build, if: \"github.ref == 'x'\", runs-on: x, steps: [{run: x}]}
  report: {needs: [test, lint], if: always(), runs-on: x, steps: [{run: x}]}
  alarm: {needs: [test, lint], if: failure(), runs-on: x, steps: [{run: x}]}
  publish: {needs: [test, lint], runs-on: x, steps: [{run: x}]}
";

    #[test]
    fn conf_ci_01_plan_runs_a_diamond_in_order() {
        let success = rounds(DIAMOND, &[], RunState::default());
        let tests = "test (a, 1) | test (a, 2) | test (b, 2) | lint | -extra";
        assert_eq!(success, ["build", tests, "report | -alarm | publish"]);
        let failure = rounds(DIAMOND, &[("test", Outcome::Failure)], RunState::default());
        assert_eq!(failure, ["build", tests, "report | alarm | -publish"]);
        // What fails at the start reaches everything behind it.
        let early = rounds(DIAMOND, &[("build", Outcome::Failure)], RunState::default());
        let skipped = "-test | -lint | -extra";
        assert_eq!(early, ["build", skipped, "report | alarm | -publish"]);
        let cancelled = RunState {
            is_cancelled: true,
            ..RunState::default()
        };
        let cancelled = rounds(DIAMOND, &[], cancelled);
        assert_eq!(cancelled, ["-build", skipped, "report | -alarm | -publish"]);
    }

    #[test]
    fn a_skipped_job_that_cannot_be_named_takes_no_name() {
        let workflow = workflow(
            "  a: {runs-on: x, steps: [{run: x}]}
  b:
    needs: a
    name: \"${{ matrix.v == 1 && 'T' || needs.a.result }}\"
    strategy: {matrix: {v: [1, 2]}}
    runs-on: x
    steps: [{run: x}]
",
        );
        let mut names = HashSet::new();
        let state = RunState::default();
        let found = workflow.skipped_names(&workflow.jobs[1], &state, &mut names);
        assert!(found.is_empty() && names.is_empty(), "{found:?}, {names:?}");
    }

    fn planned(job: &str, contexts: &[(&str, &str)]) -> Result<Vec<PlannedJob>, String> {
        let workflow = workflow(&format!("  a: {{steps: [{{run: x}}], {job}}}\n"));
        let contexts = contexts.iter().map(|(k, v)| ((*k).to_owned(), value(v)));
        let state = RunState {
            contexts: contexts.collect(),
            ..RunState::default()
        };
        let plan = workflow.plan(&workflow.jobs[0], &state, &mut HashSet::new());
        match plan.map_err(|e| e.message)? {
            Plan::Skip => Ok(Vec::new()),
            Plan::Run { jobs, .. } => Ok(jobs),
        }
    }

    #[test]
    fn conf_ci_01_plan_computes_the_settings_of_each_job() {
        let job = "runs-on: '${{ fromJSON(vars.LABELS) }}', \
                   timeout-minutes: '${{ matrix.t }}', continue-on-error: '${{ matrix.t == 5 }}', \
                   concurrency: {group: 'g-${{ github.ref }}', cancel-in-progress: true}, \
                   strategy: {max-parallel: 1, matrix: {t: [5, 6]}}, \
                   name: 'n ${{ strategy.job-index }}/${{ strategy.job-total }}'";
        let contexts = [
            ("vars", r#"{"LABELS": "[\"x\",\"y\"]"}"#),
            ("github", r#"{"ref": "m"}"#),
        ];
        let jobs = planned(job, &contexts).unwrap();
        let names: Vec<_> = jobs.iter().map(|job| job.name.as_str()).collect();
        assert_eq!(names, ["n 0/2", "n 1/2"]);
        assert_eq!(jobs[0].labels, ["x", "y"]);
        assert_eq!(jobs[1].timeout_minutes, Some(6));
        assert_eq!(
            [jobs[0].continue_on_error, jobs[1].continue_on_error],
            [true, false]
        );
        let group = Group {
            name: "g-m".into(),
            cancel_in_progress: true,
        };
        assert_eq!(jobs[0].concurrency, Some(group));
        assert_eq!(jobs[1].matrix.to_json(), value(r#"{"t": 6}"#).to_json());
    }

    #[test]
    fn conf_ci_01_plan_computes_the_images_of_containers() {
        let job = "runs-on: x, container: '${{ matrix.image }}', \
                   services: {db: {image: 'pg:${{ vars.PG }}'}, cache: {image: '${{ vars.NO }}'}}, \
                   strategy: {matrix: {image: ['debian:13', '']}}";
        let jobs = planned(job, &[("vars", r#"{"PG": 18}"#)]).unwrap();
        assert_eq!(jobs[0].image.as_deref(), Some("debian:13"));
        assert_eq!(jobs[1].image, None);
        assert_eq!(jobs[0].services, [("db".into(), "pg:18".into())]);
    }

    #[test]
    fn conf_ci_01_plan_computes_the_group_of_a_run() {
        let group = |concurrency: &str| {
            let text = format!(
                "on: push\nconcurrency: {concurrency}\n\
                 jobs: {{a: {{runs-on: x, steps: [{{run: x}}]}}}}\n"
            );
            let workflow = parse(&text, &Options::default()).workflow.unwrap();
            let github = value(r#"{"workflow": "CI", "ref": "refs/heads/a"}"#);
            let state = RunState {
                contexts: [("github".to_owned(), github)].into(),
                ..RunState::default()
            };
            workflow.group(&state).map_err(|e| e.message)
        };
        let of = |name: &str, cancel_in_progress| {
            Ok(Some(Group {
                name: name.to_owned(),
                cancel_in_progress,
            }))
        };
        assert_eq!(group("deploy"), of("deploy", false));
        assert_eq!(
            group(
                "{group: '${{ github.workflow }}-${{ github.ref }}', \
                 cancel-in-progress: \"${{ github.ref != 'refs/heads/main' }}\"}"
            ),
            of("ci-refs/heads/a", true)
        );
        // Otherwise two deployments could overlap.
        assert_eq!(group("Deploy"), group("deploy"));
        assert_eq!(group(&"x".repeat(400)), of(&"x".repeat(400), false));
        let long = "`concurrency`: the group is longer than 400 characters";
        assert_eq!(group(&"x".repeat(401)), Err(long.to_owned()));
        let empty = group("'${{ vars.NONE }}'");
        assert_eq!(empty, Err("`concurrency`: the group is empty".to_owned()));
        let none = workflow("  a: {runs-on: x, steps: [{run: x}]}\n");
        assert_eq!(none.group(&RunState::default()).unwrap(), None);
    }

    #[test]
    fn conf_ci_01_plan_gives_every_job_a_name_of_its_own() {
        let names = |job: &str| {
            let jobs = planned(job, &[("github", r#"{"ref": "a\nb"}"#)]).unwrap();
            jobs.into_iter().map(|job| job.name).collect::<Vec<_>>()
        };
        let matrix = "runs-on: x, strategy: {matrix: {v: [1, 2]}}";
        assert_eq!(names(matrix), ["a (1)", "a (2)"]);
        assert_eq!(names(&format!("name: T, {matrix}")), ["T (1)", "T (2)"]);
        let computed = format!("name: 'T ${{{{ github.ref }}}}', {matrix}");
        assert_eq!(names(&computed), ["T a b", "T a b #2"]);
        assert_eq!(names("runs-on: x, name: \"${{ '' }}\""), ["a"]);
    }

    #[test]
    fn steps_are_called_what_their_names_come_to() {
        let steps = "
      - name: 'Test ${{ matrix.v }} on ${{ github.ref }}'
        run: x
      - name: Lint
        run: x
      - run: x
      - {name: 'As ${{ env.WHO }}', run: x}
      - {name: \"${{ format('{0}', secrets.KEY) }}\", run: x}
      - {name: \"${{ hashFiles('x') }}\", run: x}
      - {name: '${{ fromJSON(matrix.v) }}', run: x}
      - {name: \"${{ '' }}\", run: x}";
        let workflow = workflow(&format!(
            "  a:\n    runs-on: x\n    strategy: {{matrix: {{v: '${{{{ fromJSON(github.v) }}}}'}}}}\n    steps:{steps}\n"
        ));
        let state = RunState {
            contexts: [(
                "github".to_owned(),
                value(r#"{"ref": "a\nb", "v": "[\"stable\", \"${{\"]"}"#),
            )]
            .into(),
            ..RunState::default()
        };
        let plan = workflow.plan(&workflow.jobs[0], &state, &mut HashSet::new());
        let Plan::Run { jobs, .. } = plan.unwrap() else {
            panic!("it's skipped")
        };
        let of = |first: &str| {
            let names = [first, "Lint"].map(|name| Some(name.to_owned()));
            let mut all = names.to_vec();
            all.resize(8, None);
            all
        };
        assert_eq!(jobs[0].step_names, of("Test stable on a b"));
        // What a value looks like isn't computed again.
        assert_eq!(jobs[1].step_names, of("Test ${{ on a b"));
    }

    #[test]
    fn very_long_names_are_cut_off_and_stay_different() {
        let job = format!(
            "runs-on: x, name: {}, strategy: {{matrix: {{v: [1, 2]}}}}",
            "\u{e4}".repeat(5000)
        );
        let names = planned(&job, &[]).unwrap().into_iter().map(|job| job.name);
        let start = format!("{}\u{2026}", "\u{e4}".repeat(200));
        let expected = [start.clone(), format!("{start} #2")];
        assert_eq!(names.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn what_cannot_be_computed_names_the_setting() {
        for (job, message) in [
            ("runs-on: '${{ vars.X }}'", "`runs-on`: a label is empty"),
            (
                "runs-on: x, timeout-minutes: '${{ vars.X }}'",
                "`timeout-minutes`: must be",
            ),
            (
                "runs-on: x, continue-on-error: '${{ vars.X }}'",
                "`continue-on-error`: must be",
            ),
            (
                "runs-on: x, concurrency: '${{ vars.X }}'",
                "`concurrency`: the group is empty",
            ),
            (
                "runs-on: x, strategy: {matrix: '${{ vars.X }}'}",
                "`strategy`: `matrix` must be",
            ),
            (r#"runs-on: x, if: "fromJSON('{')""#, "`if`: "),
            (
                "runs-on: x, container: '${{ vars.OPTION }}'",
                "`container`: `--privileged` isn't the name of an image",
            ),
            (
                "runs-on: x, services: {a: {image: '${{ vars.OPTION }}'}}",
                "`services`: `--privileged` isn't the name of an image",
            ),
        ] {
            let contexts = [("vars", r#"{"OPTION": "--privileged"}"#)];
            let error = planned(job, &contexts).unwrap_err();
            assert!(error.starts_with(message), "{job}: {error}");
        }
    }
}
