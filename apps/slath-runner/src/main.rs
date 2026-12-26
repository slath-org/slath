// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner`: runs the jobs of Slath's CI.

mod doctor;
mod register;
mod run;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Runs the jobs of Slath's CI")]
struct Cli {
    /// The configuration; without the file, everything is as usual
    #[arg(long, global = true, default_value = "/etc/slath-runner/config.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Makes this machine a runner of a server
    Register(register::Arguments),
    /// Works on jobs until it's stopped
    Run,
    /// Checks whether jobs can run here, and says what to do if not.
    /// Start it as the user that the runner runs as.
    Doctor(doctor::Arguments),
    /// Works inside a job. The runner starts this itself.
    #[command(hide = true)]
    Inside,
    /// Packs or unpacks files in a job. The runner starts this itself.
    #[command(hide = true)]
    Files { order: PathBuf },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Register(arguments) => register::register(&cli.config, arguments),
        Command::Run => run::run(&cli.config),
        Command::Doctor(arguments) => return doctor::doctor(&cli.config, &arguments),
        Command::Inside => slath_runner_lib::inside::work(std::io::stdin(), std::io::stdout())
            .map_err(|e| e.to_string()),
        Command::Files { order } => slath_runner_lib::pack::work(&order),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("slath-runner: {e}");
            ExitCode::FAILURE
        }
    }
}
