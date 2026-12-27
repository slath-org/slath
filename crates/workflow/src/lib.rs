// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! GitHub Actions workflow syntax, as Slath's server, its runner, and its
//! command line all read it. Nothing here does IO or runs anything.
#![forbid(unsafe_code)]

pub mod action;
pub mod container;
pub mod cron;
mod directory;
pub mod dispatch;
pub mod event;
pub mod expr;
#[cfg(test)]
mod features;
mod fix;
pub mod image;
pub mod job;
pub mod matrix;
pub mod outline;
pub mod pattern;
pub mod plan;
mod problem;
mod reader;
mod reads;
pub mod schema;
pub mod scopes;
pub mod secrets;
pub mod settings;
pub mod step;
pub mod strategy;
mod template;
pub mod trigger;
mod workflow;
pub mod yaml;

pub use directory::{DIRECTORY, Found, GITHUB_DIRECTORY, MAX_FILES, is_workflow_file, select};
pub use fix::{Fixed, Movable, fix, movable, pin};
pub use problem::{MAX_PROBLEMS, Position, Problem, Severity};
pub use reader::{Options, Setting, Values};
pub use reads::Named;
pub use template::{Condition, Template};
pub use workflow::{Parsed, Workflow, parse};
