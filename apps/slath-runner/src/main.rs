// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner`: runs the jobs of Slath's CI.

mod apart;
mod doctor;
mod register;
mod run;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use slath_runner_lib::config::usual_path;

#[derive(Parser)]
#[command(version, about = "Runs the jobs of Slath's CI")]
struct Cli {
    /// The configuration; without the file, everything is as usual. It's in
    /// /etc/slath-runner if that's there, or else in ~/.config/slath-runner
    #[arg(long, global = true)]
    config: Option<PathBuf>,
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
    let config = cli.config.unwrap_or_else(usual_path);
    let result = match cli.command {
        Command::Register(arguments) => register::register(&config, arguments),
        Command::Run => run::run(&config),
        Command::Doctor(arguments) => return doctor::doctor(&config, &arguments),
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
