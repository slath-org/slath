// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which jobs of a run that has ended run again.

use std::collections::HashSet;

/// A job of the run's file.
#[derive(Debug, Clone, Copy)]
pub struct Job<'a> {
    pub key: &'a str,
    pub needs: &'a [String],
    /// As it's stored, such as `success`.
    pub outcome: Option<&'a str>,
}

/// The jobs that didn't pass, and all that need one of them, directly or
/// not, in the order of the file. Those that were left out by themselves
/// stay as they are: nothing about them has changed.
pub fn after_failure<'a>(jobs: &[Job<'a>]) -> Vec<&'a str> {
    let passed = |job: &Job<'_>| matches!(job.outcome, Some("success" | "skipped"));
    let mut again: HashSet<&str> = jobs.iter().filter(|j| !passed(j)).map(|j| j.key).collect();
    // A file may name a job before those it needs.
    loop {
        let count = again.len();
        for job in jobs {
            if job.needs.iter().any(|need| again.contains(need.as_str())) {
                again.insert(job.key);
            }
        }
        if again.len() == count {
            break;
        }
    }
    let keys = jobs.iter().map(|job| job.key);
    keys.filter(|key| again.contains(key)).collect()
}

/// Those of `again` that have failed themselves: what they need stays as it
/// is. So whatever passed of their matrix still counts.
pub fn failed_themselves<'a>(jobs: &[Job<'a>], again: &[&str]) -> Vec<&'a str> {
    let runs_again = |key: &str| again.contains(&key);
    let failed = |job: &&Job<'_>| runs_again(job.key) && !job.needs.iter().any(|n| runs_again(n));
    jobs.iter().filter(failed).map(|job| job.key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(jobs: &[(&str, &[&str], &str)]) -> Vec<String> {
        let needs: Vec<Vec<String>> = jobs
            .iter()
            .map(|(_, needs, _)| needs.iter().map(|&n| n.to_owned()).collect())
            .collect();
        let jobs: Vec<Job<'_>> = jobs
            .iter()
            .zip(&needs)
            .map(|((key, _, outcome), needs)| Job {
                key,
                needs,
                outcome: Some(outcome),
            })
            .collect();
        let again = after_failure(&jobs);
        let themselves = failed_themselves(&jobs, &again);
        let told = again.iter().map(|key| {
            let mark = if themselves.contains(key) { "!" } else { "" };
            format!("{key}{mark}")
        });
        told.collect()
    }

    #[test]
    fn conf_ci_24_what_failed_runs_again_with_all_that_need_it() {
        let jobs: [(&str, &[&str], &str); 6] = [
            ("report", &["deploy"], "success"),
            ("build", &[], "success"),
            ("test", &["build"], "failure"),
            ("lint", &["build"], "success"),
            ("deploy", &["test", "lint"], "skipped"),
            ("docs", &[], "cancelled"),
        ];
        assert_eq!(again(&jobs), ["report", "test!", "deploy", "docs!"]);
    }

    #[test]
    fn conf_ci_24_nothing_runs_again_if_nothing_failed() {
        let jobs: [(&str, &[&str], &str); 2] = [("a", &[], "success"), ("b", &["a"], "skipped")];
        assert!(again(&jobs).is_empty());
        // Even if jobs need each other, which no file can have.
        let jobs: [(&str, &[&str], &str); 2] = [("a", &["b"], "failure"), ("b", &["a"], "success")];
        assert_eq!(again(&jobs), ["a", "b"]);
    }
}
