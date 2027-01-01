// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What changes in CI between two versions of the workflows. It compares
//! what the files say, whatever event comes, and runs nothing.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use slath_workflow::expr::{Object, Value};
use slath_workflow::job::Job;
use slath_workflow::outline::{Keys, Outline, outline};
use slath_workflow::plan::RunState;
use slath_workflow::settings::Permissions;
use slath_workflow::yaml::MAX_BYTES;
use slath_workflow::{Options, Workflow};

use crate::start::{File, workflow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    New,
    Gone,
    Changed,
    Same,
}

/// How much text is compared at most, both versions together,
const MOST_TEXT: usize = 2 * MAX_BYTES;
/// and how much there may be to say about it. What a workflow says for all
/// its jobs counts for each, so a short file could make a very long answer.
const MOST_SAID: usize = 1024 * 1024;

/// What a string takes besides its text.
const OF_A_STRING: usize = 48;

const TOO_MUCH: &str = "there’s too much in it to compare it here";

/// A workflow that isn't the same in both versions.
#[derive(Debug, Clone)]
pub struct WorkflowDifference {
    pub path: String,
    /// What the workflow calls itself.
    pub name: Option<String>,
    pub change: Change,
    /// What's wrong with the new version, or why it isn't compared. The
    /// lists are empty then.
    pub problem: Option<String>,
    /// The events that start it, by name.
    pub triggers: Vec<Trigger>,
    /// The keys that changed outside of its jobs and triggers.
    pub settings: Vec<String>,
    /// All jobs of both versions, for a picture of the whole.
    pub jobs: Vec<JobDifference>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub event: String,
    pub change: Change,
    /// Its settings in each version, such as `{paths: "docs/**"}`. Empty if
    /// it has none or isn't there.
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone)]
pub struct JobDifference {
    pub id: String,
    pub change: Change,
    /// The keys that changed.
    pub keys: Vec<String>,
    pub before: Option<Side>,
    pub after: Option<Side>,
}

/// What a job is in one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// Where it begins in this version of the file.
    pub line: usize,
    pub needs: Vec<String>,
    /// Its `if`, as the file has it.
    pub condition: Option<String>,
    /// The names of the jobs it becomes. Empty if only a run can tell.
    pub names: Vec<String>,
    /// The labels a runner must have, as the file has them.
    pub labels: Vec<String>,
    pub permissions: Permissions,
    /// The names of what it reads. None if it computes a name, which can be
    /// any of them.
    pub secrets: Option<BTreeSet<String>>,
    pub variables: Option<BTreeSet<String>>,
}

/// The workflows that differ, in the order of their files. An error in the
/// old version counts as if there was no file.
pub fn difference(before: &[File], after: &[File], options: &Options) -> Vec<WorkflowDifference> {
    let by_path = |files: &[File]| -> BTreeMap<String, Result<String, String>> {
        let files = files.iter();
        files
            .map(|file| (file.path.clone(), file.text.clone()))
            .collect()
    };
    let (mut before, mut after) = (by_path(before), by_path(after));
    let paths: BTreeSet<String> = before.keys().chain(after.keys()).cloned().collect();
    let (mut text_left, mut said_left) = (MOST_TEXT, MOST_SAID);
    let mut found = Vec::new();
    for path in paths {
        let (old, new) = (before.remove(&path), after.remove(&path));
        if old == new {
            continue;
        }
        let change = match (&old, &new) {
            (Some(_), Some(_)) => Change::Changed,
            (None, _) => Change::New,
            (_, None) => Change::Gone,
        };
        let size = [&old, &new].into_iter().flatten();
        let size = size.flatten().map(String::len).sum();
        let Some(left) = text_left.checked_sub(size) else {
            found.push(not_compared(path, change));
            continue;
        };
        text_left = left;
        let old = old.and_then(|text| Version::read(&text.ok()?, options).ok());
        let new = new.map(|text| text.and_then(|text| Version::read(&text, options)));
        match compare(&path, old, new, &mut said_left) {
            Ok(difference) => found.extend(difference),
            Err(TooMuch) => found.push(not_compared(path, change)),
        }
    }
    found
}

/// There's more to say than anybody would read.
struct TooMuch;

fn not_compared(path: String, change: Change) -> WorkflowDifference {
    WorkflowDifference {
        path,
        name: None,
        change,
        problem: Some(TOO_MUCH.to_owned()),
        triggers: Vec::new(),
        settings: Vec::new(),
        jobs: Vec::new(),
    }
}

/// One version of a workflow.
struct Version {
    workflow: Workflow,
    outline: Outline,
}

impl Version {
    fn read(text: &str, options: &Options) -> Result<Self, String> {
        let workflow = workflow(text, options)?;
        let outline = outline(text).unwrap_or_default();
        Ok(Self { workflow, outline })
    }

    /// `left` is how much there may still be to say.
    fn sides(&self, left: &mut usize) -> Result<BTreeMap<String, Side>, TooMuch> {
        // Without an event, nothing of these is known.
        let unknown = ["github", "slath", "inputs", "vars"].map(|name| {
            let nothing = Object::default().partly_known(name);
            (name.to_owned(), Value::from(nothing))
        });
        let state = RunState {
            contexts: unknown.into_iter().collect(),
            ..RunState::default()
        };
        let mut names = HashSet::new();
        let mut sides = BTreeMap::new();
        for job in &self.workflow.jobs {
            let side = self.side(job, &state, &mut names);
            *left = left.checked_sub(side.size()).ok_or(TooMuch)?;
            sides.insert(job.id.clone(), side);
        }
        Ok(sides)
    }

    fn side(&self, job: &Job, state: &RunState, names: &mut HashSet<String>) -> Side {
        let workflow = &self.workflow;
        let labels = job.runs_on.iter().map(|label| label.source().to_owned());
        Side {
            line: job.at.line,
            needs: job.needs.clone(),
            condition: job.condition.as_ref().map(|c| c.source.clone()),
            names: workflow.skipped_names(job, state, names),
            labels: labels.collect(),
            permissions: job.permissions.or(workflow.permissions).unwrap_or_default(),
            secrets: workflow.reads(job, "secrets").names().cloned(),
            variables: workflow.reads(job, "vars").names().cloned(),
        }
    }
}

impl Side {
    /// About how much memory it takes, and room in an answer.
    fn size(&self) -> usize {
        let lists = self.needs.iter().chain(&self.names).chain(&self.labels);
        let named = [&self.secrets, &self.variables].into_iter().flatten();
        let all = lists.chain(&self.condition).chain(named.flatten());
        all.map(|text| text.len() + OF_A_STRING).sum()
    }
}

/// None if both say the same.
fn compare(
    path: &str,
    old: Option<Version>,
    new: Option<Result<Version, String>>,
    left: &mut usize,
) -> Result<Option<WorkflowDifference>, TooMuch> {
    let path = path.to_owned();
    let nothing = Outline::default();
    let name = |version: &Version| version.workflow.name.clone();
    let (new, problem) = match new {
        Some(Ok(new)) => (Some(new), None),
        Some(Err(problem)) => {
            return Ok(Some(WorkflowDifference {
                path,
                name: old.as_ref().and_then(name),
                change: if old.is_some() {
                    Change::Changed
                } else {
                    Change::New
                },
                problem: Some(problem),
                triggers: Vec::new(),
                settings: Vec::new(),
                jobs: Vec::new(),
            }));
        }
        None => (None, None),
    };
    let change = match (&old, &new) {
        (Some(old), Some(new)) if old.outline == new.outline => return Ok(None),
        (Some(_), Some(_)) => Change::Changed,
        (None, Some(_)) => Change::New,
        (Some(_), None) => Change::Gone,
        (None, None) => return Ok(None),
    };
    let [one, two] = [&old, &new].map(|v| v.as_ref().map_or(&nothing, |v| &v.outline));
    let triggers = changes(&one.triggers, &two.triggers);
    let settings = |of: &Outline, event: &str| of.triggers.get(event).cloned().unwrap_or_default();
    let trigger = |(event, change): (&String, Change)| Trigger {
        before: settings(one, event),
        after: settings(two, event),
        event: event.clone(),
        change,
    };
    Ok(Some(WorkflowDifference {
        path,
        name: new.as_ref().or(old.as_ref()).and_then(name),
        change,
        problem,
        triggers: triggers.map(trigger).collect(),
        settings: changed(&one.settings, &two.settings),
        jobs: jobs(old.as_ref(), new.as_ref(), left)?,
    }))
}

/// The jobs in the order of the new file, then those that are gone.
fn jobs(
    old: Option<&Version>,
    new: Option<&Version>,
    left: &mut usize,
) -> Result<Vec<JobDifference>, TooMuch> {
    let mut sides = |version: Option<&Version>| match version {
        Some(version) => version.sides(left),
        None => Ok(BTreeMap::new()),
    };
    let (mut before, mut after) = (sides(old)?, sides(new)?);
    let ids = [new, old].into_iter().flatten();
    let ids = ids.flat_map(|version| version.workflow.jobs.iter().map(|job| &job.id));
    let nothing = Keys::new();
    let keys = |version: Option<&Version>, id: &str| {
        let keys = version.and_then(|version| version.outline.jobs.get(id));
        keys.unwrap_or(&nothing).clone()
    };
    let is_same = |one: &Side, two: &Side| {
        let line = one.line;
        *one == Side {
            line,
            ..two.clone()
        }
    };
    let mut jobs: Vec<JobDifference> = Vec::new();
    for id in ids {
        let (before, after) = (before.remove(id), after.remove(id));
        let keys = changed(&keys(old, id), &keys(new, id));
        let change = match (&before, &after) {
            (None, None) => continue,
            (None, Some(_)) => Change::New,
            (Some(_), None) => Change::Gone,
            // What the workflow says for all its jobs counts, too.
            (Some(one), Some(two)) if keys.is_empty() && is_same(one, two) => Change::Same,
            (Some(_), Some(_)) => Change::Changed,
        };
        jobs.push(JobDifference {
            id: id.clone(),
            change,
            keys: if change == Change::Changed {
                keys
            } else {
                Vec::new()
            },
            before,
            after,
        });
    }
    Ok(jobs)
}

/// The keys of both, with what became of them.
fn changes<'k>(one: &'k Keys, two: &'k Keys) -> impl Iterator<Item = (&'k String, Change)> {
    let all: BTreeSet<&String> = one.keys().chain(two.keys()).collect();
    all.into_iter().map(|key| {
        let change = match (one.get(key), two.get(key)) {
            (None, _) => Change::New,
            (_, None) => Change::Gone,
            (one, two) if one == two => Change::Same,
            _ => Change::Changed,
        };
        (key, change)
    })
}

fn changed(one: &Keys, two: &Keys) -> Vec<String> {
    let changed = changes(one, two).filter(|(_, change)| *change != Change::Same);
    changed.map(|(key, _)| key.clone()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_workflow::settings::Access;

    use super::*;

    fn files(texts: &[(&str, &str)]) -> Vec<File> {
        let file = |(name, text): &(&str, &str)| File {
            path: format!(".slath/workflows/{name}.yml"),
            blob: String::new(),
            text: Ok((*text).to_owned()),
        };
        texts.iter().map(file).collect()
    }

    fn sign(change: Change) -> char {
        match change {
            Change::New => '+',
            Change::Gone => '-',
            Change::Changed => '~',
            Change::Same => '=',
        }
    }

    /// Each workflow with its triggers, settings, and jobs, in one line.
    fn compared(before: &[(&str, &str)], after: &[(&str, &str)]) -> Vec<String> {
        let found = difference(&files(before), &files(after), &Options::default());
        let line = |w: &WorkflowDifference| {
            let file = w.path.rsplit('/').next().unwrap();
            let triggers = w
                .triggers
                .iter()
                .map(|t| format!("{}{}", sign(t.change), t.event));
            let jobs = w.jobs.iter().map(|job| {
                let keys = job.keys.join(" ");
                format!("{}{}({keys})", sign(job.change), job.id)
            });
            let parts = [
                format!("{}{file}", sign(w.change)),
                triggers.collect::<Vec<_>>().join(" "),
                w.settings.join(" "),
                jobs.collect::<Vec<_>>().join(" "),
            ];
            parts.join(" | ")
        };
        found.iter().map(line).collect()
    }

    const OLD: &str = "on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    needs: build
    runs-on: linux
    strategy: {matrix: {v: [1, 2]}}
    steps: [{run: test, env: {A: '${{ secrets.ONE }}'}}]
  docs: {runs-on: linux, steps: [{run: docs}]}
";

    const NEW: &str = "# The same, written another way, but for three jobs.
on:
  push: {branches: [main]}
  schedule: [{cron: '0 4 * * *'}]
permissions: {contents: read}
jobs:
  build:
    runs-on: [linux]
    # The token may do less now.
    steps: [{run: make}]
  test:
    needs: [build]
    runs-on: [linux, gpu]
    strategy: {matrix: {v: [1, 2, 3]}}
    permissions: {contents: write}
    steps: [{run: test, env: {A: '${{ secrets.TWO }}', B: '${{ vars.B }}'}}]
  deploy:
    needs: test
    runs-on: '${{ vars.RUNNER }}'
    steps: [{run: x}]
";

    #[test]
    fn conf_ci_20_the_difference_names_exactly_what_changes() {
        assert_eq!(
            compared(&[("a", OLD)], &[("a", NEW)]),
            ["~a.yml | ~push +schedule | permissions | ~build() \
              ~test(permissions runs-on steps strategy) +deploy() -docs()"]
        );
        let found = difference(
            &files(&[("a", OLD)]),
            &files(&[("a", NEW)]),
            &Options::default(),
        );
        let push = &found[0].triggers[0];
        let settings = (push.before.as_str(), push.after.as_str());
        assert_eq!(settings, ("", "{branches: \"main\"}"));
        let jobs = &found[0].jobs;
        let access = |side: &Option<Side>| {
            let permissions = side.as_ref().unwrap().permissions;
            (permissions.contents, permissions.statuses)
        };
        // Its own lines are the same, but not what its token may do.
        assert_eq!(access(&jobs[0].before), (Access::Read, Access::Write));
        assert_eq!(access(&jobs[0].after), (Access::Read, Access::None));
        let (one, two) = (
            jobs[1].before.as_ref().unwrap(),
            jobs[1].after.as_ref().unwrap(),
        );
        assert_eq!(access(&jobs[1].after), (Access::Write, Access::None));
        assert_eq!((one.names.len(), two.names.len()), (2, 3));
        assert_eq!(
            (&one.labels[..], &two.labels[..]),
            (&["linux".into()][..], &["linux".into(), "gpu".into()][..])
        );
        let names = |names: &[&str]| Some(names.iter().map(|&n| n.to_owned()).collect());
        assert_eq!(
            (&one.secrets, &two.secrets),
            (&names(&["ONE"]), &names(&["TWO"]))
        );
        assert_eq!(two.variables, names(&["B"]));
        let deploy = jobs[2].after.as_ref().unwrap();
        assert_eq!(deploy.labels, ["${{ vars.RUNNER }}"]);
        assert_eq!(deploy.names, ["deploy"]);
        assert!(jobs[3].after.is_none());
    }

    #[test]
    fn conf_ci_20_the_difference_lists_only_workflows_that_change() {
        let quoted = OLD.replace("run: make", "run: \"make\"");
        let quoted = quoted.replace("  docs:", "  # A comment.\n  docs:");
        assert!(compared(&[("a", OLD)], &[("a", &quoted)]).is_empty());
        let small = "on: [push, pull_request]\njobs: {a: {runs-on: x, steps: [{run: x}]}}\n";
        assert_eq!(
            compared(&[("a", OLD), ("b", small)], &[("a", OLD), ("c", small)]),
            [
                "-b.yml | -pull_request -push |  | -a()",
                "+c.yml | +pull_request +push |  | +a()"
            ]
        );
    }

    #[test]
    fn conf_ci_20_a_version_with_errors_says_so() {
        let options = Options::default();
        let broken = files(&[("a", "on: push\njobs: 1\n")]);
        let found = difference(&files(&[("a", OLD)]), &broken, &options);
        assert_eq!((found.len(), found[0].change), (1, Change::Changed));
        assert!(found[0].problem.as_ref().unwrap().starts_with("Line 2: "));
        assert!(found[0].jobs.is_empty());
        // Once it's repaired, all of it is new: before, it ran nothing.
        let found = difference(&broken, &files(&[("a", OLD)]), &options);
        assert_eq!((found[0].change, found[0].jobs.len()), (Change::New, 3));
        assert!(found[0].problem.is_none());
    }

    #[test]
    fn a_short_file_cannot_make_a_huge_answer() {
        let job = "runs-on: linux, steps: [{run: x}]";
        let small = format!("on: push\njobs: {{a: {{{job}}}}}\n");
        // What the workflow reads counts for each of its many jobs.
        let secrets = (0..400).map(|n| format!("  V{n}: '${{{{ secrets.V{n} }}}}'\n"));
        let jobs = (0..200).map(|n| format!("  j{n}: {{{job}}}\n"));
        let (secrets, jobs): (String, String) = (secrets.collect(), jobs.collect());
        let wide = format!("on: push\nenv:\n{secrets}jobs:\n{jobs}");
        assert!(wide.len() < 40_000);
        let long = format!("{small}# {}", "x".repeat(MAX_BYTES - 1000));
        let after = [
            ("a", wide.as_str()),
            ("b", &long),
            ("c", &long),
            ("d", &long),
            ("e", &small),
        ];
        let found = difference(
            &files(&[("a", &small)]),
            &files(&after),
            &Options::default(),
        );
        let said = found
            .iter()
            .map(|f| (f.change, f.problem.as_deref(), f.jobs.len()));
        let expected = [
            (Change::Changed, Some(TOO_MUCH), 0),
            (Change::New, None, 1),
            (Change::New, Some(TOO_MUCH), 0),
            (Change::New, Some(TOO_MUCH), 0),
            (Change::New, None, 1),
        ];
        assert_eq!(said.collect::<Vec<_>>(), expected);
    }
}
