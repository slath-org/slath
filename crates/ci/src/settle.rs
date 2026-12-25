// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How a job of a workflow file ended, from what runners reported about it.
//! With a matrix, these are several jobs that can end differently.

use slath_workflow::expr::Object;
use slath_workflow::plan::{Finished, Outcome};

/// One job that a runner had, or that was cancelled before.
#[derive(Debug, Clone)]
pub struct Ended {
    /// As the database calls it.
    pub state: String,
    pub continue_on_error: bool,
    pub outputs: Object,
}

/// The outcome and outputs that other jobs see. `jobs` are all that the job
/// of the file has become, in the order in which they ended.
pub fn settle(jobs: Vec<Ended>) -> Finished {
    let mut outcome = Outcome::Success;
    let mut outputs = Object::default();
    for job in jobs {
        let one = match job.state.as_str() {
            "success" => Outcome::Success,
            "cancelled" => Outcome::Cancelled,
            // Also `error`: a runner that got lost proves nothing.
            _ if job.continue_on_error => Outcome::Success,
            _ => Outcome::Failure,
        };
        // Once one has failed, the others are often cancelled for it.
        outcome = match (outcome, one) {
            (Outcome::Failure, _) | (_, Outcome::Failure) => Outcome::Failure,
            (Outcome::Cancelled, _) | (_, Outcome::Cancelled) => Outcome::Cancelled,
            _ => Outcome::Success,
        };
        // As on GitHub, the last one that sets an output wins, but one that
        // leaves it empty doesn't take away what another has set.
        for (name, value) in job.outputs.iter() {
            if !value.to_text().is_empty() || outputs.get(name).is_none() {
                outputs.set(name, value.clone());
            }
        }
    }
    Finished { outcome, outputs }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ended(state: &str, continue_on_error: bool, outputs: &[(&str, &str)]) -> Ended {
        let outputs = outputs.iter().map(|(name, value)| (*name, (*value).into()));
        Ended {
            state: state.to_owned(),
            continue_on_error,
            outputs: outputs.collect(),
        }
    }

    #[test]
    fn conf_ci_01_a_matrix_ends_as_its_worst_job() {
        let of = |states: &[&str]| {
            let jobs = states.iter().map(|state| ended(state, false, &[]));
            settle(jobs.collect()).outcome
        };
        assert_eq!(of(&["success", "success"]), Outcome::Success);
        assert_eq!(of(&["success", "cancelled"]), Outcome::Cancelled);
        assert_eq!(of(&["failure", "cancelled", "success"]), Outcome::Failure);
        assert_eq!(of(&["cancelled", "error"]), Outcome::Failure);
        // Whatever isn't known never counts as passed.
        assert_eq!(of(&["success", "new"]), Outcome::Failure);
    }

    #[test]
    fn conf_ci_01_a_job_that_may_fail_does_not_fail_the_run() {
        let of = |jobs: &[(&str, bool)]| {
            let jobs = jobs.iter().map(|(state, may)| ended(state, *may, &[]));
            settle(jobs.collect()).outcome
        };
        assert_eq!(
            of(&[("failure", true), ("success", false)]),
            Outcome::Success
        );
        assert_eq!(
            of(&[("failure", true), ("failure", false)]),
            Outcome::Failure
        );
        assert_eq!(of(&[("cancelled", true)]), Outcome::Cancelled);
    }

    #[test]
    fn conf_ci_01_the_last_job_that_sets_an_output_wins() {
        let jobs = vec![
            ended("success", false, &[("version", "1"), ("only", "a")]),
            ended("success", false, &[("version", "2"), ("none", "")]),
            ended("success", false, &[("version", ""), ("only", "")]),
        ];
        let outputs = settle(jobs).outputs;
        let mut found: Vec<(&str, String)> = outputs
            .iter()
            .map(|(name, value)| (name, value.to_text().to_string()))
            .collect();
        found.sort_unstable();
        let expected = [("none", ""), ("only", "a"), ("version", "2")];
        assert_eq!(
            found,
            expected.map(|(name, value)| (name, value.to_owned()))
        );
    }
}
