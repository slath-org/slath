// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an event would run, before it happens. The code that starts real
//! runs decides here, too, on the assumption that every job succeeds. What
//! depends on something that nobody can know yet says on what, instead of
//! guessing.

use std::collections::{BTreeMap, BTreeSet};

use slath_workflow::event::Event;
use slath_workflow::expr::{Object, Value};
use slath_workflow::job::Job;
use slath_workflow::plan::{Finished, Outcome, PlannedJob, RunState};
use slath_workflow::settings::Permissions;
use slath_workflow::{Options, Workflow};

use crate::progress::{Next, Progress, Skipped};
use crate::start::{File, Start, starts};

/// A workflow that the event is for.
#[derive(Debug, Clone)]
pub struct Preview {
    pub path: String,
    /// What the names of statuses call it.
    pub name: String,
    pub result: Result<Vec<JobPreview>, String>,
    /// It doesn't run, since nothing that it's for has changed.
    pub is_left_out: bool,
}

/// A job of the file.
#[derive(Debug, Clone)]
pub struct JobPreview {
    pub id: String,
    pub needs: Vec<String>,
    pub fate: Fate,
    pub permissions: Permissions,
    /// The names of what it reads. None if it computes a name, which can be
    /// any of them.
    pub secrets: Option<BTreeSet<String>>,
    pub variables: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone)]
pub enum Fate {
    /// More than one only with a matrix.
    Runs(Vec<Planned>),
    /// It runs, but its names, labels, or matrix depend on this value.
    RunsSomehow { unknown: String },
    /// Whether it runs depends on this value.
    MayRun { unknown: String },
    Skipped {
        why: Skipped,
        /// It would run if a job that it needs failed.
        runs_after_failure: bool,
    },
    /// One of its settings can't be computed, so it fails.
    Fails(String),
}

/// A job as its runner gets it.
#[derive(Debug, Clone)]
pub struct Planned {
    /// The name of its status.
    pub context: String,
    pub name: String,
    /// The labels a runner must have, all of them.
    pub labels: Vec<String>,
    /// The container that its steps run in.
    pub image: Option<String>,
}

/// What an event would run. Of the `contexts`, those that aren't complete
/// have to say so ([`Object::partly_known`]).
pub fn preview(
    files: Vec<File>,
    options: &Options,
    event: &Event<'_>,
    contexts: &BTreeMap<String, Value>,
) -> Vec<Preview> {
    let starts = starts(files, options, event);
    starts.iter().map(|start| of(start, contexts)).collect()
}

impl Preview {
    /// The names of the jobs that run, as far as they're known.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let jobs = self.result.iter().flatten();
        jobs.flat_map(|job| match &job.fate {
            Fate::Runs(all) => all.iter().map(|job| job.name.as_str()).collect(),
            _ => vec![job.id.as_str()],
        })
    }
}

/// Stands for a secret whose name a workflow computes.
pub const ANY_SECRET: &str = "*";

impl Preview {
    /// The names of the secrets that its jobs read, without the job's own
    /// token. Those of jobs that the event can't start don't count.
    #[must_use]
    pub fn secrets(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for job in self.jobs_that_can_run() {
            match &job.secrets {
                Some(secrets) => names.extend(secrets.iter().cloned()),
                None => _ = names.insert(ANY_SECRET.to_owned()),
            }
        }
        names.remove("GITHUB_TOKEN");
        names.into_iter().collect()
    }

    /// Whether one of its jobs may sign in to other services.
    #[must_use]
    pub fn wants_identity(&self) -> bool {
        self.jobs_that_can_run().any(|job| job.permissions.id_token)
    }

    /// Without those that the event can't start.
    fn jobs_that_can_run(&self) -> impl Iterator<Item = &JobPreview> {
        let jobs = self.result.iter().flatten();
        jobs.filter(|job| match &job.fate {
            Fate::Runs(_) | Fate::RunsSomehow { .. } | Fate::MayRun { .. } => true,
            Fate::Skipped {
                runs_after_failure, ..
            } => *runs_after_failure,
            Fate::Fails(_) => false,
        })
    }
}

/// What one of the workflows would run that an event starts.
pub fn of(start: &Start, contexts: &BTreeMap<String, Value>) -> Preview {
    Preview {
        path: start.path.clone(),
        name: start.name.clone(),
        is_left_out: start.is_left_out,
        result: match &start.workflow {
            Ok(_) if start.is_left_out => Ok(Vec::new()),
            Ok(workflow) => jobs(workflow, &start.name, contexts.clone()),
            Err(problem) => Err(problem.clone()),
        },
    }
}

fn jobs(
    workflow: &Workflow,
    name: &str,
    mut contexts: BTreeMap<String, Value>,
) -> Result<Vec<JobPreview>, String> {
    for context in ["github", "slath"] {
        if let Some(Value::Object(github)) = contexts.get(context) {
            let mut github = Object::clone(github);
            github.set("workflow", name.into());
            contexts.insert(context.to_owned(), github.into());
        }
    }
    let mut progress = Progress {
        state: RunState {
            contexts,
            ..RunState::default()
        },
        ..Progress::default()
    };
    if let Err(e) = workflow.group(&progress.state)
        && e.unknown.is_none()
    {
        return Err(e.message);
    }
    let mut fates: BTreeMap<&str, Fate> = BTreeMap::new();
    while fates.len() < workflow.jobs.len() {
        let is_decided = |id: &String| fates.contains_key(id.as_str());
        let is_ready = |job: &&Job| !is_decided(&job.id) && job.needs.iter().all(is_decided);
        let ready: Vec<&Job> = workflow.jobs.iter().filter(is_ready).collect();
        if ready.is_empty() {
            // Jobs that need each other are an error of the file.
            break;
        }
        for job in ready {
            fates.insert(&job.id, fate(&mut progress, workflow, job, name));
        }
    }
    let preview = |job: &Job| {
        let names = |context| workflow.reads(job, context).names().cloned();
        Some(JobPreview {
            id: job.id.clone(),
            needs: job.needs.clone(),
            fate: fates.remove(job.id.as_str())?,
            permissions: job.permissions.or(workflow.permissions).unwrap_or_default(),
            secrets: names("secrets"),
            variables: names("vars"),
        })
    };
    Ok(workflow.jobs.iter().filter_map(preview).collect())
}

/// Decides about a job, and how the run goes on after it.
fn fate(progress: &mut Progress, workflow: &Workflow, job: &Job, name: &str) -> Fate {
    let (fate, outcome) = match progress.decide(workflow, job, name) {
        Ok(Next::Queue { jobs, .. }) => {
            let planned = |(context, job): (String, PlannedJob)| Planned {
                context,
                name: job.name,
                labels: job.labels,
                image: job.image,
            };
            let jobs = jobs.into_iter().map(|job| (job.context, job.planned));
            (Fate::Runs(jobs.map(planned).collect()), Outcome::Success)
        }
        Ok(Next::Skip { why, .. }) => {
            let runs_after_failure = runs_after_failure(workflow, job, &progress.state);
            let fate = Fate::Skipped {
                why,
                runs_after_failure,
            };
            (fate, Outcome::Skipped)
        }
        Ok(Next::Cancel) => {
            let why = "the run is cancelled".to_owned();
            (Fate::Fails(why), Outcome::Cancelled)
        }
        Ok(Next::Fail { why, .. }) => (Fate::Fails(why), Outcome::Failure),
        Err(error) => match error.unknown {
            None => (Fate::Fails(error.message), Outcome::Failure),
            Some(unknown) if matches!(workflow.runs(job, &progress.state), Ok(true)) => {
                (Fate::RunsSomehow { unknown }, Outcome::Success)
            }
            Some(unknown) => {
                progress.state.open.insert(job.id.clone());
                return Fate::MayRun { unknown };
            }
        },
    };
    let mut outputs = Object::default();
    if outcome == Outcome::Success && !job.outputs.is_empty() {
        outputs = outputs.partly_known(&format!("needs.{}.outputs", job.id));
    }
    let finished = Finished { outcome, outputs };
    progress.state.finished.insert(job.id.clone(), finished);
    fate
}

/// Whether a skipped job is there for the case that one before it fails.
fn runs_after_failure(workflow: &Workflow, job: &Job, state: &RunState) -> bool {
    let mut state = state.clone();
    for id in &job.needs {
        let failed = Finished {
            outcome: Outcome::Failure,
            outputs: Object::default(),
        };
        state.finished.insert(id.clone(), failed);
        state.open.remove(id);
    }
    matches!(workflow.runs(job, &state), Ok(true))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_workflow::event::Files;
    use slath_workflow::parse;

    use super::*;

    fn file(name: &str, text: &str) -> File {
        File {
            path: format!(".slath/workflows/{name}"),
            blob: String::new(),
            text: Ok(text.to_owned()),
        }
    }

    fn contexts(vars: &str) -> BTreeMap<String, Value> {
        let github = r#"{"event_name": "push", "ref": "refs/heads/main"}"#;
        let object = |text: &str, name: &str| match serde_json::from_str(text).unwrap() {
            Value::Object(object) => Object::clone(&object).partly_known(name).into(),
            other => other,
        };
        let entries = [("github", github), ("vars", vars)];
        let entries = entries.map(|(name, text)| (name.to_owned(), object(text, name)));
        entries.into_iter().collect()
    }

    const PUSH: Event<'static> = Event::PushedBranch {
        name: "main",
        files: Files::Known(&["src/a.rs"]),
    };

    /// Each job with its fate, in few words.
    fn fates(jobs: &str, vars: &str) -> Vec<String> {
        let files = vec![file("a.yml", &format!("on: push\njobs:\n{jobs}"))];
        let found = preview(files, &Options::default(), &PUSH, &contexts(vars));
        let jobs = found[0].result.as_ref().unwrap().iter();
        let line = |job: &JobPreview| {
            let fate = match &job.fate {
                Fate::Runs(jobs) => {
                    let jobs = jobs.iter();
                    let jobs = jobs.map(|j| format!("{} on {}", j.name, j.labels.join("+")));
                    jobs.collect::<Vec<_>>().join(", ")
                }
                Fate::RunsSomehow { unknown } => format!("runs, but {unknown}"),
                Fate::MayRun { unknown } => format!("may run: {unknown}"),
                Fate::Skipped {
                    why,
                    runs_after_failure,
                } => {
                    let after = if *runs_after_failure {
                        ", but after a failure"
                    } else {
                        ""
                    };
                    format!("{why:?}{after}")
                }
                Fate::Fails(why) => format!("fails: {why}"),
            };
            format!("{}: {fate}", job.id)
        };
        jobs.map(line).collect()
    }

    #[test]
    fn conf_ci_20_jobs_are_planned_as_if_all_succeed() {
        let jobs = "
  build: {runs-on: linux, steps: [{run: x}]}
  test:
    needs: build
    runs-on: [linux, big]
    strategy: {matrix: {v: [1, 2]}}
    steps: [{run: x}]
  tag: {if: \"startsWith(github.ref, 'refs/tags/')\", runs-on: linux, steps: [{run: x}]}
  after-tag: {needs: tag, runs-on: linux, steps: [{run: x}]}
  alarm: {needs: [test, tag], if: failure(), runs-on: linux, steps: [{run: x}]}
  report: {needs: alarm, if: always(), runs-on: linux, steps: [{run: x}]}
";
        assert_eq!(
            fates(jobs, "{}"),
            [
                "build: build on linux",
                "test: test (1) on linux+big, test (2) on linux+big",
                "tag: Condition",
                "after-tag: Before",
                "alarm: Condition, but after a failure",
                "report: report on linux",
            ]
        );
    }

    #[test]
    fn conf_ci_12_only_secrets_of_jobs_that_can_start_count() {
        let job = |settings: &str, value: &str| {
            let step = format!("{{run: x, env: {{A: '${{{{ {value} }}}}'}}}}");
            format!("{{{settings} runs-on: x, steps: [{step}]}}\n")
        };
        let secrets = |jobs: String| {
            let files = vec![file("a.yml", &format!("on: push\njobs:\n{jobs}"))];
            let found = preview(files, &Options::default(), &PUSH, &contexts("{}"));
            found[0].secrets().join(" ")
        };
        let token = job("", "secrets.GITHUB_TOKEN || github.token");
        let tag = "if: \"startsWith(github.ref, 'refs/tags/')\",";
        let never = job(tag, "secrets.TAG");
        let after = job("needs: a, if: failure(),", "secrets.ALARM");
        let all = format!("  a: {token}  b: {never}");
        assert_eq!(secrets(all.clone()), "");
        assert_eq!(secrets(format!("{all}  c: {after}")), "ALARM");
        let maybe = job("if: vars.X == 'y',", "secrets.MAYBE");
        assert_eq!(secrets(format!("{all}  c: {maybe}")), "MAYBE");
        let computed = job("", "secrets[github.ref]");
        assert_eq!(secrets(format!("{all}  c: {computed}")), ANY_SECRET);
    }

    #[test]
    fn conf_ci_20_what_nobody_can_know_is_named() {
        let jobs = "
  changes: {runs-on: x, outputs: {list: a, web: b}, steps: [{run: x}]}
  each:
    needs: changes
    runs-on: x
    strategy: {matrix: {p: '${{ fromJSON(needs.changes.outputs.list) }}'}}
    steps: [{run: x}]
  after-each: {needs: each, runs-on: x, steps: [{run: x}]}
  web: {needs: changes, if: needs.changes.outputs.web == 'true', runs-on: x, steps: [{run: x}]}
  after-web: {needs: web, runs-on: x, steps: [{run: x}]}
  far-after-web: {needs: after-web, if: success(), runs-on: x, steps: [{run: x}]}
  always: {needs: web, if: always(), runs-on: x, steps: [{run: x}]}
  if-web: {needs: web, if: always() && needs.web.result == 'success', runs-on: x, steps: [{run: x}]}
  not-here:
    needs: changes
    if: github.event_name == 'schedule' && needs.changes.outputs.web == 'true'
    runs-on: x
    steps: [{run: x}]
  all: {needs: [changes, web], if: \"always() && !contains(needs.*.result, 'failure')\", runs-on: x, steps: [{run: x}]}
  actor: {if: github.actor != 'bot', runs-on: x, steps: [{run: x}]}
";
        assert_eq!(
            fates(jobs, "{}"),
            [
                "changes: changes on x",
                "each: runs, but needs.changes.outputs.list",
                "after-each: after-each on x",
                "web: may run: needs.changes.outputs.web",
                "after-web: may run: needs.web.result",
                "far-after-web: may run: needs.after-web.result",
                "always: always on x",
                "if-web: may run: needs.web",
                "not-here: Condition",
                "all: may run: needs",
                "actor: may run: github.actor",
            ]
        );
    }

    #[test]
    fn conf_ci_20_variables_count_once_they_are_given() {
        let jobs = "
  a: {runs-on: '${{ vars.RUNNER }}', if: vars.DEPLOY == 'yes', steps: [{run: x}]}
  b: {runs-on: '${{ github.nothing || vars.RUNNER }}', steps: [{run: x}]}
  c: {runs-on: x, timeout-minutes: '${{ fromJSON(vars.DEPLOY) }}', steps: [{run: x}]}
";
        let open = [
            "a: may run: vars.DEPLOY",
            "b: runs, but github.nothing",
            "c: runs, but vars.DEPLOY",
        ];
        assert_eq!(fates(jobs, "{}"), open);
        let given = fates(jobs, r#"{"DEPLOY": "yes", "RUNNER": "mac"}"#);
        assert_eq!(given[0], "a: a on mac");
        assert!(
            given[2].starts_with("c: fails: `timeout-minutes`"),
            "{given:?}"
        );
    }

    #[test]
    fn conf_ci_20_workflows_say_why_they_do_not_run() {
        let job = "jobs: {a: {runs-on: x, permissions: {contents: write}, \
                   steps: [{run: x, env: {A: '${{ secrets.ONE }}'}}]}}";
        let files = vec![
            file("a.yml", &format!("on: push\n{job}\n")),
            file(
                "b.yml",
                &format!("on: {{push: {{paths: [docs/**]}}}}\n{job}\n"),
            ),
            file("c.yml", &format!("on: pull_request\n{job}\n")),
            file("d.yml", "on: push\njobs: 1\n"),
            file(
                "e.yml",
                &format!("on: push\nconcurrency: \"${{{{ '' }}}}\"\n{job}\n"),
            ),
        ];
        let found = preview(files, &Options::default(), &PUSH, &contexts("{}"));
        let line = |p: &Preview| {
            let result = match &p.result {
                Ok(jobs) => jobs.len().to_string(),
                Err(why) => why.clone(),
            };
            format!("{} {}: {result}", p.name, p.is_left_out)
        };
        let lines: Vec<_> = found.iter().map(line).collect();
        assert_eq!(lines[..2], ["a.yml false: 1", "b.yml true: 0"]);
        assert!(lines[2].starts_with("d.yml false: Line 2: "), "{lines:?}");
        assert_eq!(lines[3], "e.yml false: `concurrency`: the group is empty");
        assert_eq!(lines.len(), 4);
        let job = &found[0].result.as_ref().unwrap()[0];
        assert_eq!(job.secrets, Some(BTreeSet::from(["ONE".to_owned()])));
        assert_eq!(job.variables, Some(BTreeSet::new()));
        assert_eq!(
            job.permissions.contents,
            slath_workflow::settings::Access::Write
        );
    }

    /// A run in which every job succeeds, as the server goes through it.
    #[test]
    fn conf_ci_20_the_preview_is_what_a_run_does() {
        let jobs = "
  a: {runs-on: x, name: 'A ${{ github.ref }}', steps: [{run: x}]}
  b: {needs: a, runs-on: x, name: Same, strategy: {matrix: {v: [1, 2], w: [p, q]}}, steps: [{run: x}]}
  c: {needs: a, runs-on: x, name: 'Same (1, p)', steps: [{run: x}]}
  d: {needs: [b, c], if: failure(), runs-on: x, steps: [{run: x}]}
  e: {needs: [b, d], if: '!failure()', runs-on: x, steps: [{run: x}]}
  f: {needs: e, runs-on: x, steps: [{run: x}]}
";
        let text = format!("name: Tests\non: push\njobs:{jobs}");
        let (options, contexts) = (Options::default(), contexts("{}"));
        let found = preview(vec![file("a.yml", &text)], &options, &PUSH, &contexts);
        let mut foreseen = Vec::new();
        for job in found[0].result.as_ref().unwrap() {
            if let Fate::Runs(jobs) = &job.fate {
                foreseen.extend(jobs.iter().map(|job| job.context.clone()));
            }
        }

        let workflow = parse(&text, &options).workflow.unwrap();
        let mut progress = Progress::default();
        progress.state.contexts = contexts;
        let mut real = Vec::new();
        loop {
            let mut queued = Vec::new();
            for (id, next) in progress.advance(&workflow, &found[0].name) {
                if let Next::Queue { jobs, .. } = next {
                    real.extend(jobs.into_iter().map(|job| job.context));
                    queued.push(id);
                }
            }
            if queued.is_empty() {
                break;
            }
            for id in queued {
                let (outcome, outputs) = (Outcome::Success, Object::default());
                let finished = Finished { outcome, outputs };
                progress.state.finished.insert(id, finished);
            }
        }
        foreseen.sort();
        real.sort();
        assert_eq!(foreseen, real);
        // One is behind a skipped job and has no condition of its own.
        assert_eq!(real.len(), 7);
    }
}
