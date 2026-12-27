// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an event would run, as text for people.

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt::Write;

use slath_ci::preview::{Fate, JobPreview, Preview};
use slath_ci::progress::Skipped;

use super::{Kind, Situation, permissions};
use crate::ci::{plural, printable};

pub fn report<P: Borrow<Preview>>(situation: &Situation, workflows: &[P]) -> String {
    let workflows = || workflows.iter().map(Borrow::borrow);
    let mut out = String::new();
    let _ = writeln!(out, "{}", printable(&situation.title()));
    let mut counts = [0; 3];
    for workflow in workflows() {
        let (name, path) = (printable(&workflow.name), printable(&workflow.path));
        let _ = write!(out, "\n{name} ({path})");
        let jobs = match &workflow.result {
            Err(problem) => {
                let _ = writeln!(out, "\n  \u{2717} {}", printable(problem));
                continue;
            }
            Ok(_) if workflow.is_left_out => {
                out.push_str(": doesn't run, since no file it's for changes\n");
                continue;
            }
            Ok(jobs) => jobs,
        };
        out.push('\n');
        let lines: Vec<Line> = in_order(jobs).into_iter().flat_map(lines).collect();
        let width = |of: fn(&Line) -> &str| {
            let widths = lines.iter().map(|line| of(line).chars().count());
            widths.max().unwrap_or_default().min(40)
        };
        let (names, says) = (width(|line| &line.name), width(|line| &line.says));
        for line in &lines {
            let row = format!(
                "  {} {:names$}  {:says$}  {}",
                line.mark, line.name, line.says, line.after
            );
            let _ = writeln!(out, "{}", printable(row.trim_end()));
            for detail in &line.details {
                let _ = writeln!(out, "      {}", printable(detail));
            }
            match line.mark {
                RUNS => counts[0] += 1,
                MAY_RUN => counts[1] += 1,
                _ => counts[2] += 1,
            }
        }
    }
    let [runs, may_run, not] = counts;
    // Nobody knows yet how many a matrix makes.
    let jobs = workflows().flat_map(|w| w.result.iter().flatten());
    let is_open = |job: &JobPreview| matches!(job.fate, Fate::RunsSomehow { .. });
    let least = if jobs.into_iter().any(is_open) {
        "at least "
    } else {
        ""
    };
    let mut total = format!("{least}{} would run", plural(runs, "job"));
    for (count, what) in [(may_run, "may run"), (not, "won't")] {
        if count > 0 {
            let _ = write!(total, ", {count} {what}");
        }
    }
    let _ = writeln!(out, "\n{total}");
    out
}

const RUNS: char = '\u{25cf}';
const MAY_RUN: char = '\u{25d0}';
const SKIPPED: char = '\u{25cb}';
const FAILS: char = '\u{2717}';

struct Line {
    mark: char,
    name: String,
    says: String,
    after: String,
    details: Vec<String>,
}

/// Those that start first come first.
fn in_order(jobs: &[JobPreview]) -> Vec<&JobPreview> {
    let mut rounds: BTreeMap<&str, usize> = BTreeMap::new();
    // A job is one round behind the last one it needs. The longest way has
    // as many rounds as there are jobs.
    for _ in jobs {
        for job in jobs {
            let needs = job.needs.iter().filter_map(|id| rounds.get(id.as_str()));
            let round = needs.max().map_or(0, |last| last + 1);
            rounds.insert(&job.id, round);
        }
    }
    let mut ordered: Vec<&JobPreview> = jobs.iter().collect();
    ordered.sort_by_key(|job| rounds.get(job.id.as_str()));
    ordered
}

fn lines(job: &JobPreview) -> Vec<Line> {
    let line = |mark, name: &str, says: String| Line {
        mark,
        name: name.to_owned(),
        says,
        after: match job.needs.as_slice() {
            [] => String::new(),
            needs => format!("after {}", needs.join(", ")),
        },
        details: Vec::new(),
    };
    let mut lines = match &job.fate {
        Fate::Runs(jobs) => {
            let on = |labels: &[String]| format!("on {}", labels.join(", "));
            let lines = jobs
                .iter()
                .map(|job| line(RUNS, &job.name, on(&job.labels)));
            lines.collect()
        }
        Fate::RunsSomehow { unknown } => {
            vec![line(
                RUNS,
                &job.id,
                format!("its details depend on {unknown}"),
            )]
        }
        Fate::MayRun { unknown } => vec![line(MAY_RUN, &job.id, format!("depends on {unknown}"))],
        Fate::Skipped {
            why,
            runs_after_failure,
        } => {
            let says = match (runs_after_failure, why) {
                (true, _) => "only after a failure",
                (false, Skipped::Condition) => "its condition doesn't hold",
                (false, _) => "a job before it doesn't run",
            };
            vec![line(SKIPPED, &job.id, says.to_owned())]
        }
        Fate::Fails(why) => vec![line(FAILS, &job.id, why.clone())],
    };
    let is_skipped = matches!(job.fate, Fate::Skipped { .. });
    if let (Some(last), false) = (lines.last_mut(), is_skipped) {
        last.details = details(job);
    }
    lines
}

/// What a job gets that others don't.
fn details(job: &JobPreview) -> Vec<String> {
    let writes = permissions(job.permissions).into_iter();
    // Every job may report statuses unless its workflow says otherwise.
    let writes = writes.filter(|(name, access)| *access == "write" && *name != "statuses");
    let writes: Vec<_> = writes.map(|(name, _)| name).collect();
    let mut details = Vec::new();
    if !writes.is_empty() {
        details.push(format!("may write: {}", writes.join(", ")));
    }
    for (what, names) in [("secrets", &job.secrets), ("variables", &job.variables)] {
        match names {
            None => details.push(format!("{what}: any, since a name is computed")),
            Some(names) if names.is_empty() => {}
            Some(names) => {
                let names: Vec<_> = names.iter().map(String::as_str).collect();
                details.push(format!("{what}: {}", names.join(", ")));
            }
        }
    }
    details
}

impl Situation {
    /// What happens, and what its changes were compared with.
    fn title(&self) -> String {
        let branch = self.branch.as_deref();
        let mut title = match (&self.tag, self.kind) {
            (Some(tag), _) => return format!("A push of the tag {tag}"),
            (None, Kind::Push) => format!("A push to {}", branch.unwrap_or_default()),
            (None, Kind::MergeRequest) => {
                let from = branch.map(|branch| format!(" from {branch}"));
                let target = self.target.as_deref().unwrap_or_default();
                format!("A merge request{} into {target}", from.unwrap_or_default())
            }
            (None, Kind::Manual) => return "A start by hand".to_owned(),
        };
        let _ = match (&self.changed, &self.since) {
            (Some(files), Some(since)) => {
                let files = plural(files.len(), "file");
                write!(title, ": {files} changed since {}", since.name)
            }
            (Some(files), None) => write!(title, ": {} changed", plural(files.len(), "file")),
            // As the server does it, too.
            (None, _) => write!(title, ", with nothing to compare: `paths` don't count"),
        };
        title
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use slath_ci::start::File;
    use slath_workflow::DIRECTORY;
    use slath_workflow::expr::Object;

    use super::super::is_fine;
    use super::*;

    fn file(name: &str, text: &str) -> File {
        File {
            path: format!("{DIRECTORY}/{name}"),
            blob: String::new(),
            text: Ok(text.to_owned()),
        }
    }

    #[test]
    fn conf_ci_20_the_answer_shows_at_a_glance_what_runs() {
        let tests = "name: Tests
on: push
jobs:
  report: {needs: [test, changes], if: always(), runs-on: linux, steps: [{run: x}]}
  changes: {runs-on: linux, outputs: {web: x}, steps: [{run: x}]}
  test:
    needs: changes
    runs-on: [linux, big]
    strategy: {matrix: {v: [1, 2]}}
    permissions: {contents: write, statuses: write}
    steps: [{run: x, env: {A: '${{ secrets.KEY }}', B: '${{ vars.B }}', C: '${{ vars.A }}'}}]
  web: {needs: changes, if: needs.changes.outputs.web, runs-on: linux, steps: [{run: x}]}
  alarm: {needs: test, if: failure(), runs-on: linux, steps: [{run: x}]}
  main: {if: github.ref_name == 'main', runs-on: linux, steps: [{run: x}]}
";
        let docs = "on: {push: {paths: [docs/**]}}
jobs: {a: {runs-on: x, steps: [{run: x}]}}
";
        let situation = Situation {
            branch: Some("feature".into()),
            changed: Some(vec!["src/a.rs".into()]),
            ..Situation::default()
        };
        let files = vec![file("ci.yml", tests), file("docs.yml", docs)];
        let workflows = situation.preview(files, Object::default());
        assert!(workflows.iter().all(is_fine));
        assert_eq!(
            report(&situation, &workflows),
            "A push to feature: 1 file changed

Tests (.slath/workflows/ci.yml)
  \u{25cf} changes   on linux
  \u{25cb} main      its condition doesn't hold
  \u{25cf} test (1)  on linux, big                         after changes
  \u{25cf} test (2)  on linux, big                         after changes
      may write: contents
      secrets: KEY
      variables: A, B
  \u{25d0} web       depends on needs.changes.outputs.web  after changes
  \u{25cf} report    on linux                              after test, changes
  \u{25cb} alarm     only after a failure                  after test

docs.yml (.slath/workflows/docs.yml): doesn't run, since no file it's for changes

4 jobs would run, 1 may run, 2 won't
"
        );
    }

    #[test]
    fn conf_ci_20_what_cannot_run_is_an_error() {
        let files = vec![
            file(
                "a.yml",
                "on: push\njobs: {a: {runs-on: '${{ github.x }}', steps: [{run: x}]}}\n",
            ),
            file("b.yml", "on: push\njobs: [\u{1b}[2J]\n"),
        ];
        let situation = Situation {
            branch: Some("main".into()),
            ..Situation::default()
        };
        let workflows = situation.preview(files, Object::default());
        assert!(!workflows.iter().any(is_fine));
        let report = report(&situation, &workflows);
        let start = "A push to main, with nothing to compare: `paths` don't count\n";
        assert!(report.starts_with(start), "{report}");
        assert!(
            report.contains("\u{2717} a  `runs-on`: a label is empty"),
            "{report}"
        );
        assert!(!report.contains('\u{1b}'), "{report}");
        assert!(
            report.ends_with("\n0 jobs would run, 1 won't\n"),
            "{report}"
        );
    }

    #[test]
    fn a_matrix_that_is_not_known_yet_makes_the_total_the_least() {
        let text = "on: push
jobs:
  a: {runs-on: x, outputs: {list: x}, steps: [{run: x}]}
  b:
    needs: a
    runs-on: x
    strategy: {matrix: {v: '${{ fromJSON(needs.a.outputs.list) }}'}}
    steps: [{run: x}]
";
        let situation = Situation::default();
        let workflows = situation.preview(vec![file("a.yml", text)], Object::default());
        let report = report(&situation, &workflows);
        let line = "\u{25cf} b  its details depend on needs.a.outputs.list  after a\n";
        assert!(report.contains(line), "{report}");
        assert!(
            report.ends_with("\nat least 2 jobs would run\n"),
            "{report}"
        );
    }
}
