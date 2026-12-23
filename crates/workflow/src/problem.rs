// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What's wrong with a workflow file, and where.

use std::fmt;

/// A place in a file; both count from 1, columns in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The workflow doesn't run.
    Error,
    /// It runs, but probably not as meant.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub at: Position,
    pub severity: Severity,
    pub message: String,
}

impl Problem {
    pub(crate) fn error(at: Position, message: impl Into<String>) -> Self {
        Self {
            at,
            severity: Severity::Error,
            message: message.into(),
        }
    }

    pub(crate) fn warning(at: Position, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(at, message)
        }
    }
}

/// The most problems reported for one file. Each has a message and a place
/// to work out, so a file made of nothing but mistakes would cost a lot.
pub const MAX_PROBLEMS: usize = 200;

/// The problems found so far in a file.
#[derive(Debug, Default)]
pub(crate) struct Problems {
    list: Vec<Problem>,
    failed: bool,
    left_out: bool,
}

impl Problems {
    /// Adds a problem, unless there are too many: then it only counts.
    /// Errors take the place of warnings. Returns whether it was added.
    pub fn push(&mut self, problem: Problem) -> bool {
        let is_error = problem.severity == Severity::Error;
        self.failed |= is_error;
        if self.list.len() < MAX_PROBLEMS {
            self.list.push(problem);
            return true;
        }
        self.left_out = true;
        let mut warnings = self.list.iter_mut().rev();
        let warning = warnings.find(|p| is_error && p.severity == Severity::Warning);
        warning.map(|warning| *warning = problem).is_some()
    }

    /// Whether there was an error, listed or not.
    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// In the order of the file; the last one says if there are more.
    pub fn into_list(mut self) -> Vec<Problem> {
        self.list.sort_by_key(|problem| problem.at);
        if self.left_out
            && let Some(last) = self.list.last()
        {
            let message = format!("only {MAX_PROBLEMS} problems are listed; there are more");
            self.list.push(if self.failed {
                Problem::error(last.at, message)
            } else {
                Problem::warning(last.at, message)
            });
        }
        self.list
    }
}

/// `3:7: error: …`, to follow a file's name and a colon.
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        let Position { line, column } = self.at;
        write!(f, "{line}:{column}: {severity}: {}", self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_counts_even_if_there_is_no_room_for_it() {
        let at = |line| Position { line, column: 1 };
        let mut problems = Problems::default();
        for line in 1..=MAX_PROBLEMS {
            assert!(problems.push(Problem::warning(at(line), "w")));
        }
        assert!(!problems.push(Problem::warning(at(999), "w")));
        assert!(!problems.failed());
        for _ in 0..MAX_PROBLEMS {
            assert!(problems.push(Problem::error(at(1), "e")));
        }
        assert!(!problems.push(Problem::error(at(1), "e")));
        assert!(problems.failed());
        let list = problems.into_list();
        assert_eq!(list.len(), MAX_PROBLEMS + 1);
        assert!(list.iter().all(|p| p.severity == Severity::Error));
        assert!(list[MAX_PROBLEMS].message.contains("there are more"));
    }
}
