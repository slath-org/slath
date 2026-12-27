// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The expressions between `${{` and `}}`.
//!
//! [`parse`] checks an expression against the contexts and functions its
//! place in a workflow offers, so a mistake shows before anything runs.
//! [`Expr::evaluate`] computes it from an [`Env`]. The rules are GitHub's,
//! and GitHub's own test cases run against this engine.

mod compare;
mod eval;
mod functions;
mod lexer;
mod parser;
#[cfg(test)]
mod tests;
mod value;

pub use eval::Env;
pub use functions::Function;
pub use parser::{Expr, Index, Operator, Scope, parse};
pub use value::{Object, Value};

pub(crate) use compare::text_to_number;

/// The longest expression, in characters.
pub const MAX_LENGTH: usize = 21_000;
/// How deeply an expression may nest.
pub const MAX_DEPTH: usize = 50;
/// How much text one evaluation may hold at a time, in bytes of UTF-16, as
/// GitHub counts it.
pub const MAX_MEMORY: usize = 1024 * 1024;

/// What's wrong with an expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    /// Where, in characters from the start; none for an error that shows
    /// only while evaluating.
    pub at: Option<usize>,
    /// The value that nobody can know yet, such as `needs.build.outputs.name`,
    /// if that's what is wrong.
    pub unknown: Option<String>,
}

impl Error {
    pub(crate) fn at(message: impl Into<String>, at: usize) -> Self {
        Self {
            message: message.into(),
            at: Some(at),
            unknown: None,
        }
    }

    pub fn evaluation(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            at: None,
            unknown: None,
        }
    }

    pub fn unknown(value: String) -> Self {
        Self {
            unknown: Some(value.clone()),
            ..Self::evaluation(format!("`{value}` isn't known yet"))
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
