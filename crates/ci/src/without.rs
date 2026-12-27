// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a job shows that runs again without the change it's for, with only
//! the change's tests. Slath says what it saw, never whether the tests are
//! good ones.

use std::fmt::Write;

use sha2::{Digest, Sha256};
use slath_runner_protocol::report::{Outcome, StepState};

use crate::context::MAX_LENGTH;

/// How the names of these checks end. No job's own does.
pub(crate) const SUFFIX: &str = " without the change";

/// The name of the check that says what a job showed, from that of the
/// job's own.
pub fn context(of_job: &str) -> String {
    const ROOM: usize = MAX_LENGTH - SUFFIX.len();
    if of_job.len() <= ROOM {
        return format!("{of_job}{SUFFIX}");
    }
    // Long names often differ only at the end, as those of a matrix do.
    let digest = Sha256::digest(of_job);
    let code = digest.iter().take(4).fold(String::new(), |mut code, byte| {
        let _ = write!(code, "{byte:02x}");
        code
    });
    let end = format!(" {code}{SUFFIX}");
    let start = of_job.get(..MAX_LENGTH - end.len()).unwrap_or_default();
    format!("{}{end}", start.trim_end())
}

/// Whether a check says something about the change itself, so that it counts
/// from the change's own commit, whichever one lands.
pub fn is_about_change(context: &str) -> bool {
    context.ends_with(SUFFIX)
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    Passed,
    Failed,
    /// It says nothing about the tests, for this reason.
    Nothing(String),
}

impl Seen {
    /// Of a job that ran with the change.
    pub fn with(state: &str, message: Option<&str>) -> Self {
        match state {
            "success" => Self::Passed,
            "failure" => Self::Failed,
            _ => Self::Nothing(why(state, message)),
        }
    }

    /// Of a job that ran without it. Only a program that ran and failed
    /// counts: a checkout that didn't work, or a job that took too long,
    /// fails with any tests.
    pub fn without(state: &str, message: Option<&str>, steps: &[StepState]) -> Self {
        let failed = steps.iter().find_map(|step| match step {
            StepState::Finished {
                outcome: Outcome::Failure,
                exit_code,
                ..
            } => Some(*exit_code),
            _ => None,
        });
        match (state, failed) {
            ("success", _) => Self::Passed,
            ("failure", Some(Some(_))) => Self::Failed,
            _ => Self::Nothing(why(state, message)),
        }
    }
}

fn why(state: &str, message: Option<&str>) -> String {
    match (message, state) {
        (Some(message), _) => message.to_owned(),
        (None, "cancelled") => "Cancelled".to_owned(),
        (None, _) => "Ended without running the tests".to_owned(),
    }
}

/// How far a job is without the change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Without {
    /// It waits for all such jobs to pass with the change.
    NotYet,
    Runs,
    Ended(Seen),
}

/// What the check says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// As for any status.
    pub state: &'static str,
    pub words: String,
}

/// `with` is missing while the job runs with the change. What it showed
/// without the change counts from then on, since neither the tests nor the
/// code before the change differ if the job runs with it again. Only if that
/// fails, the tests don't pass with the change anymore.
pub fn verdict(has_tests: bool, with: Option<&Seen>, without: &Without) -> Verdict {
    let (state, words) = match (with, without) {
        _ if !has_tests => ("skipped", "No tests were added or changed"),
        (Some(Seen::Failed), _) => ("failure", "They fail with the change"),
        (_, Without::Ended(Seen::Failed)) => {
            ("success", "They fail without the change and pass with it")
        }
        (_, Without::Ended(Seen::Passed)) => ("failure", "They pass without the change, too"),
        (_, Without::Ended(Seen::Nothing(why))) => ("error", why.as_str()),
        (_, Without::Runs) => ("pending", "Tests run without the change"),
        (Some(Seen::Nothing(why)), _) => ("error", why.as_str()),
        (Some(Seen::Passed) | None, _) => ("pending", "Waits for the tests with the change"),
    };
    Verdict {
        state,
        words: words.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::context::job_context;

    #[test]
    fn conf_ci_14_a_check_is_named_after_its_job() {
        let own = context("ci/Tests/unit");
        assert_eq!(own, "ci/Tests/unit without the change");
        let long = |end: &str| format!("ci/Tests/{}{end}", "x".repeat(90));
        let (one, two) = (context(&long("1")), context(&long("2")));
        assert_ne!(one, two);
        for name in [&one, &two] {
            assert!(name.len() <= MAX_LENGTH && name.ends_with(SUFFIX), "{name}");
        }
        // A job can't pass for the check of another one.
        let mut taken = HashSet::new();
        let job = job_context("Tests", "unit without the change", &mut taken);
        assert_eq!(job, "ci/Tests/unit without the change 2");
    }

    #[test]
    fn conf_ci_14_only_a_program_that_failed_shows_anything() {
        let step = |outcome, exit_code| StepState::Finished {
            started_ms: 0,
            took_ms: 1,
            outcome,
            exit_code,
        };
        let without = |state, steps: &[StepState]| Seen::without(state, None, steps);
        let ignored = step(Outcome::IgnoredFailure, Some(1));
        let failed = step(Outcome::Failure, Some(101));
        assert_eq!(without("failure", &[ignored, failed]), Seen::Failed);
        assert_eq!(without("success", &[ignored]), Seen::Passed);
        // The checkout, which has no program of its own.
        let nothing = Seen::Nothing("Ended without running the tests".to_owned());
        let checkout = step(Outcome::Failure, None);
        assert_eq!(without("failure", &[checkout, failed]), nothing);
        assert_eq!(without("failure", &[]), nothing);
        assert_eq!(without("error", &[failed]), nothing);
        let late = Seen::without("failure", Some("It took too long"), &[]);
        assert_eq!(late, Seen::Nothing("It took too long".to_owned()));
        let cancelled = Seen::with("cancelled", None);
        assert_eq!(cancelled, Seen::Nothing("Cancelled".to_owned()));
    }

    #[test]
    fn conf_ci_14_a_missing_answer_never_counts_as_one() {
        let nothing = || Seen::Nothing("Cancelled".to_owned());
        let state = |with: Option<Seen>, without| verdict(true, with.as_ref(), &without).state;
        for (with, without, expected) in [
            (None, Without::NotYet, "pending"),
            (Some(Seen::Passed), Without::NotYet, "pending"),
            (Some(Seen::Passed), Without::Runs, "pending"),
            (Some(Seen::Passed), Without::Ended(Seen::Failed), "success"),
            (Some(Seen::Passed), Without::Ended(Seen::Passed), "failure"),
            (Some(Seen::Passed), Without::Ended(nothing()), "error"),
            (Some(Seen::Failed), Without::NotYet, "failure"),
            (Some(nothing()), Without::NotYet, "error"),
            // The job runs with the change again.
            (None, Without::Ended(Seen::Failed), "success"),
            (Some(Seen::Failed), Without::Ended(Seen::Failed), "failure"),
            (Some(nothing()), Without::Ended(Seen::Failed), "success"),
        ] {
            assert_eq!(state(with, without), expected);
        }
        let none = verdict(false, Some(&Seen::Passed), &Without::NotYet);
        assert_eq!(none.state, "skipped");
    }
}
