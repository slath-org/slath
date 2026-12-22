// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The expressions between `${{` and `}}`.
//!
//! [`parse`] checks an expression against the contexts and functions its
//! place in a workflow offers, so a mistake shows before anything runs.
//! The rules are GitHub's.

mod compare;
mod functions;
mod lexer;
mod parser;
#[cfg(test)]
mod tests;
mod value;

pub use functions::Function;
pub use parser::{Expr, Index, Operator, Scope, parse};
pub use value::{Object, Value};

/// The longest expression, in characters.
pub const MAX_LENGTH: usize = 21_000;
/// How deeply an expression may nest.
pub const MAX_DEPTH: usize = 50;
/// What's wrong with an expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    /// Where, in characters from the start; none for an error that shows
    /// only while evaluating.
    pub at: Option<usize>,
}

impl Error {
    fn at(message: impl Into<String>, at: usize) -> Self {
        Self {
            message: message.into(),
            at: Some(at),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
