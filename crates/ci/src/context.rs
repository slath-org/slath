// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The names under which jobs report the status of a commit, such as
//! `ci/Tests/build`.
//!
//! The latest status of a name wins, and branch rules require a name. So
//! two jobs must never share one: a job that passes could hide the failure
//! of the other.

use std::collections::{HashMap, HashSet};

use crate::without::SUFFIX;

/// The most characters the name of a status has.
pub const MAX_LENGTH: usize = 100;
/// What's left for a workflow, so that there's room for its job.
const MAX_WORKFLOW: usize = 40;

/// What the workflows of a commit are called in the names of statuses, in
/// the same order. Each is given by the name of its file and the name it
/// gives itself. Workflows that would be called the same are told apart by
/// their files.
pub fn workflow_names(workflows: &[(&str, Option<&str>)]) -> Vec<String> {
    let names: Vec<String> = workflows
        .iter()
        .map(|(file, name)| {
            let name = plain(name.unwrap_or_default(), MAX_WORKFLOW);
            if name.is_empty() {
                plain(file, MAX_WORKFLOW)
            } else {
                name
            }
        })
        .collect();
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for name in &names {
        *uses.entry(name).or_default() += 1;
    }
    let mut taken = HashSet::new();
    let name = |((file, _), name): (&(&str, Option<&str>), &String)| {
        if uses.get(name.as_str()) == Some(&1) {
            return name.clone();
        }
        // A file's name says which one is meant, also if another workflow
        // is added; that of the first would silently pass to the new one.
        plain(&format!("{file} {name}"), MAX_WORKFLOW)
    };
    let names = workflows.iter().zip(&names).map(name);
    names
        .map(|name| unique(&name, MAX_WORKFLOW, &mut taken))
        .collect()
}

/// The name for the status of a job. `workflow` comes from
/// [`workflow_names`], and `taken` are the names of the run's other jobs.
pub fn job_context(workflow: &str, job: &str, taken: &mut HashSet<String>) -> String {
    let start = format!("ci/{workflow}/");
    let job = plain(job, MAX_LENGTH - start.len().min(MAX_LENGTH - 1));
    let job = if job.is_empty() { "job" } else { &job };
    unique(&format!("{start}{job}"), MAX_LENGTH, taken)
}

/// The name for the status of a workflow whose file has errors. It never
/// looks like that of a job, which has another `/`.
pub fn file_context(path: &str) -> String {
    let file = path.rsplit_once('/').map_or(path, |(_, file)| file);
    let file = plain(file, MAX_WORKFLOW);
    let file = if file.is_empty() { "workflow" } else { &file };
    format!("ci/{file}")
}

/// The text with only what the name of a status may contain: letters,
/// digits, spaces, and `.`, `_`, `/`, `:`, `-`. In the settings of a
/// branch, commas and the like separate names, so `test (a, 1)` becomes
/// `test a 1`.
fn plain(text: &str, max: usize) -> String {
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || "._/:-".contains(c);
    let words = text
        .split(|c| !is_allowed(c))
        .filter(|word| !word.is_empty());
    let mut plain = String::new();
    for word in words {
        if !plain.is_empty() {
            plain.push(' ');
        }
        plain.push_str(word);
        if plain.len() >= max {
            break;
        }
    }
    cut(&plain, max).to_owned()
}

/// `text` is ASCII.
fn cut(text: &str, max: usize) -> &str {
    text.get(..max).unwrap_or(text).trim_end()
}

fn unique(name: &str, max: usize, taken: &mut HashSet<String>) -> String {
    let mut candidate = name.to_owned();
    let mut number = 1;
    // Names with that end belong to other checks, which say how a job does
    // without the change.
    while candidate.ends_with(SUFFIX) || !taken.insert(candidate.clone()) {
        number += 1;
        let end = format!(" {number}");
        candidate = format!("{}{end}", cut(name, max - end.len()));
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contexts(workflow: &str, jobs: &[&str]) -> Vec<String> {
        let mut taken = HashSet::new();
        let context = |job: &&str| job_context(workflow, job, &mut taken);
        jobs.iter().map(context).collect()
    }

    #[test]
    fn conf_ci_01_statuses_have_names_that_rules_can_require() {
        let jobs = [
            "build",
            "test (ubuntu-26.04, 1)",
            "Prüfung: a/b",
            "漢字",
            "",
        ];
        let expected = [
            "ci/CI/build",
            "ci/CI/test ubuntu-26.04 1",
            "ci/CI/Pr fung: a/b",
            "ci/CI/job",
            "ci/CI/job 2",
        ];
        assert_eq!(contexts("CI", &jobs), expected);
        let long = "x".repeat(300);
        for name in contexts("CI", &[&long, &long, &"é a".repeat(200)]) {
            assert!(name.len() <= MAX_LENGTH && name.is_ascii(), "{name}");
        }
    }

    #[test]
    fn conf_ci_05_a_broken_file_reports_under_its_own_name() {
        let path = |file: &str| file_context(&format!(".slath/workflows/{file}"));
        assert_eq!(path("tests.yml"), "ci/tests.yml");
        assert_eq!(path("a, b.yml"), "ci/a b.yml");
        assert_eq!(path("漢字"), "ci/workflow");
        assert!(path(&"x".repeat(300)).len() <= MAX_LENGTH);
        let job = job_context("tests.yml", "", &mut HashSet::new());
        assert_eq!(job.matches('/').count(), 2);
    }

    #[test]
    fn conf_ci_01_statuses_of_two_jobs_never_share_a_name() {
        let jobs = ["t (a, b)", "t (a b)", "t a b", "t a b 2"];
        let names = contexts("CI", &jobs);
        let expected = [
            "ci/CI/t a b",
            "ci/CI/t a b 2",
            "ci/CI/t a b 3",
            "ci/CI/t a b 2 2",
        ];
        assert_eq!(names, expected);
        // The numbers stay within the limit too.
        let long = ["y".repeat(200), "y".repeat(201)];
        let names = contexts("CI", &[&long[0], &long[1]]);
        assert_ne!(names[0], names[1]);
        assert_eq!(names[1].len(), MAX_LENGTH);
    }

    #[test]
    fn conf_ci_01_statuses_tell_workflows_of_the_same_name_apart() {
        let names = workflow_names(&[
            ("a.yml", Some("CI")),
            ("b.yml", Some("(CI)")),
            ("c.yml", None),
            ("d.yml", Some("Lint")),
            ("e.yml", Some("c.yml")),
            ("f.yml", Some("漢字")),
        ]);
        let expected = [
            "a.yml CI",
            "b.yml CI",
            "c.yml c.yml",
            "Lint",
            "e.yml c.yml",
            "f.yml",
        ];
        assert_eq!(names, expected);
        let long = "z".repeat(90);
        let files = [format!("{long}1.yml"), format!("{long}2.yml")];
        let names = workflow_names(&[(&files[0], None), (&files[1], None)]);
        assert_ne!(names[0], names[1]);
        assert!(names.iter().all(|name| name.len() <= MAX_WORKFLOW));
    }
}
