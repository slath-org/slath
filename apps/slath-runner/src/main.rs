// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner`: runs the jobs of Slath's CI.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Runs the jobs of Slath's CI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Works inside a job. The runner starts this itself.
    #[command(hide = true)]
    Inside,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Inside => slath_runner_lib::inside::work(std::io::stdin(), std::io::stdout()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("slath-runner: {e}");
            ExitCode::FAILURE
        }
    }
}
