// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! GitHub Actions workflow syntax, as Slath's server, its runner, and its
//! command line all read it. Nothing here does IO or runs anything.
#![forbid(unsafe_code)]

pub mod container;
pub mod cron;
pub mod expr;
#[cfg(test)]
mod features;
mod fix;
pub mod job;
pub mod pattern;
mod problem;
mod reader;
pub mod schema;
mod scopes;
pub mod settings;
pub mod step;
pub mod strategy;
mod template;
pub mod trigger;
mod workflow;
pub mod yaml;

pub use fix::{Fixed, fix};
pub use problem::{MAX_PROBLEMS, Position, Problem, Severity};
pub use reader::{Options, Setting, Values};
pub use template::{Condition, Template};
pub use workflow::{DIRECTORY, MAX_FILES, Parsed, Workflow, is_workflow_file, parse};
