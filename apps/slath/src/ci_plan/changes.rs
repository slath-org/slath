// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What changes in the workflows themselves, for people and for tools.

use std::collections::BTreeSet;
use std::fmt::Write;

use serde_json::{Value as Json, json};
use slath_ci::difference::{Change, JobDifference, Side, Trigger, WorkflowDifference};

use super::{Changes, permissions};
use crate::ci::{plural, printable};

/// Nothing if the workflows are the same.
pub fn report(changes: &Changes) -> String {
    let mut out = String::new();
    if changes.workflows.is_empty() {
        return out;
    }
    let since = printable(&changes.since);
    let _ = writeln!(out, "\nWhat changes in CI since {since}");
    for workflow in &changes.workflows {
        let _ = writeln!(out);
        for line in lines(workflow) {
            let _ = writeln!(out, "{}", printable(&line));
        }
    }
    out
}

fn sign(change: Change) -> char {
    match change {
        Change::New => '+',
        Change::Gone => '-',
        Change::Changed => '~',
        Change::Same => ' ',
    }
}

fn lines(workflow: &WorkflowDifference) -> Vec<String> {
    let sign_of = sign(workflow.change);
    let mut lines = vec![match &workflow.name {
        Some(name) => format!("{sign_of} {name} ({})", workflow.path),
        None => format!("{sign_of} {}", workflow.path),
    }];
    if let Some(problem) = &workflow.problem {
        let problems = problem.lines().map(|line| format!("    \u{2717} {line}"));
        lines.extend(problems);
        return lines;
    }
    let is_other = |change: Change| change != Change::Same;
    for trigger in workflow.triggers.iter().filter(|t| is_other(t.change)) {
        lines.push(format!("  {} on {}", sign(trigger.change), of(trigger)));
    }
    if workflow.change == Change::Changed && !workflow.settings.is_empty() {
        let settings = workflow.settings.join(", ");
        lines.push(format!("    for all jobs: {settings}"));
    }
    for job in workflow.jobs.iter().filter(|job| is_other(job.change)) {
        lines.push(format!("  {} {}", sign(job.change), job.id));
        let details = details(job).into_iter();
        lines.extend(details.map(|detail| format!("      {detail}")));
    }
    lines
}

/// The event with its settings, or what becomes of them.
fn of(trigger: &Trigger) -> String {
    let settings = |text: &String| match text.as_str() {
        "" => "any".to_owned(),
        text => text.to_owned(),
    };
    let (before, after) = (settings(&trigger.before), settings(&trigger.after));
    match trigger.change {
        Change::Changed => format!("{}: {before} \u{2192} {after}", trigger.event),
        Change::New if !trigger.after.is_empty() => format!("{}: {after}", trigger.event),
        _ => trigger.event.clone(),
    }
}

/// What's different for whoever has to trust the job, then the rest.
fn details(job: &JobDifference) -> Vec<String> {
    let Some(after) = &job.after else {
        return Vec::new();
    };
    let before = job.before.as_ref();
    let mut details = Vec::new();
    let mut from_to = |what: &str, one: Option<String>, two: String| match one {
        Some(one) if one == two => {}
        Some(one) => details.push(format!("{what}: {one} \u{2192} {two}")),
        None => details.push(format!("{what}: {two}")),
    };
    let count = |side: &Side| match side.names.len() {
        0 => "a number only the run knows".to_owned(),
        n => plural(n, "job"),
    };
    if before.is_some() || after.names.len() != 1 {
        from_to("runs as", before.map(count), count(after));
    }
    let needs = |side: &Side| match side.needs.as_slice() {
        [] => "nothing".to_owned(),
        needs => needs.join(", "),
    };
    if before.is_some() || !after.needs.is_empty() {
        from_to("after", before.map(needs), needs(after));
    }
    let condition = |side: &Side| side.condition.clone().unwrap_or_else(|| "none".to_owned());
    let has_condition = [before, Some(after)].into_iter().flatten();
    if has_condition
        .into_iter()
        .any(|side| side.condition.is_some())
    {
        from_to("if", before.map(condition), condition(after));
    }
    let labels = |side: &Side| side.labels.join(", ");
    from_to("runner", before.map(labels), labels(after));

    let new = permissions(after.permissions);
    let old = before.map(|side| permissions(side.permissions));
    let changed: Vec<_> = match old {
        Some(old) => {
            let pairs = old.into_iter().zip(new).filter(|(old, new)| old != new);
            let change =
                pairs.map(|((name, old), (_, new))| format!("{name} {old} \u{2192} {new}"));
            change.collect()
        }
        // Every job may report statuses unless its workflow says otherwise.
        None => {
            let writes = new.into_iter().filter(|(_, access)| *access == "write");
            let writes = writes.filter(|(name, _)| *name != "statuses");
            writes
                .map(|(name, access)| format!("{name} {access}"))
                .collect()
        }
    };
    if !changed.is_empty() {
        details.push(format!("token: {}", changed.join(", ")));
    }
    let secrets = names(before.map(|side| &side.secrets), &after.secrets);
    let variables = names(before.map(|side| &side.variables), &after.variables);
    for (what, names) in [("secrets", secrets), ("variables", variables)] {
        if !names.is_empty() {
            details.push(format!("{what}: {}", names.join(", ")));
        }
    }
    let told = ["if", "needs", "permissions", "runs-on"];
    let others = job.keys.iter().map(String::as_str);
    let others: Vec<_> = others.filter(|key| !told.contains(key)).collect();
    if !others.is_empty() {
        details.push(format!("changed: {}", others.join(", ")));
    }
    details
}

type Names = Option<BTreeSet<String>>;

/// The names that come and go. Without a set of names it can be any.
fn names(before: Option<&Names>, after: &Names) -> Vec<String> {
    let nothing = Some(BTreeSet::new());
    match (before.unwrap_or(&nothing), after) {
        (Some(before), Some(after)) => {
            let new = after.difference(before).map(|name| format!("+{name}"));
            new.chain(before.difference(after).map(|name| format!("-{name}")))
                .collect()
        }
        (None, None) => Vec::new(),
        (Some(_), None) => vec!["+any, since a name is computed".to_owned()],
        (None, Some(after)) => {
            let only = after.iter().map(String::as_str).collect::<Vec<_>>();
            let only = if only.is_empty() {
                "none".to_owned()
            } else {
                only.join(", ")
            };
            vec![format!("any \u{2192} {only}")]
        }
    }
}

pub fn as_json(changes: &Changes) -> Json {
    let name = |change: Change| match change {
        Change::New => "new",
        Change::Gone => "gone",
        Change::Changed => "changed",
        Change::Same => "same",
    };
    let side = |side: &Side| {
        json!({
            "line": side.line,
            "needs": side.needs,
            "condition": side.condition,
            "names": side.names,
            "labels": side.labels,
            "permissions": super::json::by_name(side.permissions),
            "secrets": side.secrets,
            "variables": side.variables,
        })
    };
    let job = |job: &JobDifference| {
        json!({
            "id": job.id,
            "change": name(job.change),
            "keys": job.keys,
            "before": job.before.as_ref().map(side),
            "after": job.after.as_ref().map(side),
        })
    };
    let workflow = |workflow: &WorkflowDifference| {
        let triggers = workflow.triggers.iter();
        let trigger = |t: &Trigger| {
            json!({
                "event": t.event,
                "change": name(t.change),
                "before": t.before,
                "after": t.after,
            })
        };
        json!({
            "path": workflow.path,
            "name": workflow.name,
            "change": name(workflow.change),
            "error": workflow.problem,
            "triggers": triggers.map(trigger).collect::<Vec<_>>(),
            "settings": workflow.settings,
            "jobs": workflow.jobs.iter().map(job).collect::<Vec<_>>(),
        })
    };
    json!({
        "since": changes.since,
        "workflows": changes.workflows.iter().map(workflow).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use slath_ci::difference::difference;
    use slath_ci::start::File;
    use slath_workflow::Options;

    use super::*;

    fn changes(before: Option<&str>, after: Option<&str>) -> Changes {
        let file = |text: &str| File {
            path: ".slath/workflows/ci.yml".to_owned(),
            blob: String::new(),
            text: Ok(text.to_owned()),
        };
        let [before, after] = [before, after].map(|t| t.map(file).into_iter().collect::<Vec<_>>());
        Changes {
            since: "origin/main".to_owned(),
            workflows: difference(&before, &after, &Options::default()),
        }
    }

    const OLD: &str = "name: CI
on: push
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    needs: build
    runs-on: linux
    strategy: {matrix: {v: [1, 2]}}
    steps: [{run: x, env: {A: '${{ secrets.ONE }}'}}]
  docs: {runs-on: linux, steps: [{run: x}]}
";

    #[test]
    fn conf_ci_20_changes_name_what_a_reviewer_has_to_know() {
        let new = "name: CI
on: {push: {branches: [main]}, workflow_dispatch: }
env: {B: '${{ vars.B }}'}
jobs:
  build: {runs-on: linux, steps: [{run: make}]}
  test:
    runs-on: [linux, gpu]
    if: github.ref_name == 'main'
    strategy: {matrix: {v: [1, 2, 3]}}
    permissions: {contents: write}
    steps: [{run: x, env: {A: '${{ secrets.TWO }}'}}]
  deploy:
    needs: test
    runs-on: linux
    permissions: {contents: write, statuses: write}
    steps: [{run: x, env: {A: '${{ secrets[matrix.key] }}'}}]
";
        assert_eq!(
            report(&changes(Some(OLD), Some(new))),
            "
What changes in CI since origin/main

~ CI (.slath/workflows/ci.yml)
  ~ on push: any \u{2192} {branches: \"main\"}
  + on workflow_dispatch
    for all jobs: env
  ~ build
      variables: +B
  ~ test
      runs as: 2 jobs \u{2192} 3 jobs
      after: build \u{2192} nothing
      if: none \u{2192} github.ref_name == 'main'
      runner: linux \u{2192} linux, gpu
      token: contents read \u{2192} write, statuses write \u{2192} none
      secrets: +TWO, -ONE
      variables: +B
      changed: steps, strategy
  + deploy
      after: test
      runner: linux
      token: contents write
      secrets: +any, since a name is computed
      variables: +B
  - docs
"
        );
    }

    #[test]
    fn conf_ci_20_changes_are_only_shown_if_there_are_some() {
        assert_eq!(report(&changes(Some(OLD), Some(OLD))), "");
        let gone = report(&changes(Some(OLD), None));
        assert!(gone.contains("\n- CI (.slath/workflows/ci.yml)\n  - on push\n  - build\n"));
        let broken = report(&changes(Some(OLD), Some("on: push\njobs: 1\n")));
        assert!(
            broken.contains("\n~ CI (.slath/workflows/ci.yml)\n    \u{2717} Line 2: "),
            "{broken}"
        );
    }
}
