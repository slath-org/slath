// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci run`: runs what an event would start, on this machine and
//! without the server. What runs is decided by the server's code, and how
//! by the runner's.

#[expect(dead_code, reason = "the command comes in a later commit")]
mod prepare;
#[expect(dead_code, reason = "the command comes in a later commit")]
mod show;
#[expect(dead_code, reason = "the command comes in a later commit")]
mod space;

use std::path::PathBuf;

use crate::ci_event::Happens;

#[derive(Debug, clap::Args)]
pub struct Asked {
    /// Only these workflows: the name of a file, or what it's called
    /// (default: all that the event starts).
    workflows: Vec<String>,
    /// Only this job, and those it needs; may be repeated.
    #[arg(long = "job", value_name = "ID")]
    only: Vec<String>,
    #[command(flatten)]
    happens: Happens,
    /// An input for `--event manual`; may be repeated.
    #[arg(long = "input", value_name = "NAME=VALUE")]
    inputs: Vec<String>,
    /// A file with secrets, a line `NAME=VALUE` for each. Nobody else may
    /// be able to read it.
    #[arg(long, value_name = "FILE")]
    secrets: Option<PathBuf>,
}
