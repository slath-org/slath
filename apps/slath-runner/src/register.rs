// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner register`.

use std::io::Read;
use std::path::Path;

use clap::Args;
use slath_runner_lib::client::Server;
use slath_runner_lib::config::{Config, HAS_CONTAINERS, Identity};
use slath_runner_lib::steps::Machine;
use slath_runner_protocol::{Mode, Register, Secret, this_machine};

#[derive(Args)]
pub struct Arguments {
    /// The server's address, such as `https://git.example.org`
    server: String,
    /// The registration token; read from standard input if it's missing
    #[arg(long, env = "SLATH_RUNNER_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// What the server calls it; the machine's name if it's missing
    #[arg(long)]
    name: Option<String>,
    /// Another label that jobs can ask for with `runs-on`; may be repeated
    #[arg(long = "label")]
    labels: Vec<String>,
    /// Runs jobs on this machine itself instead of in containers. Nothing
    /// keeps them from it, so use one that has no other purpose.
    #[arg(long)]
    host: bool,
    /// Takes one job and is gone
    #[arg(long)]
    ephemeral: bool,
}

pub fn register(config: &Path, arguments: Arguments) -> Result<(), String> {
    if !arguments.host && !HAS_CONTAINERS {
        return Err(
            "here, jobs run on the machine itself, not in containers. Nothing keeps them \
             from it. If it has no other purpose, add `--host`."
                .to_owned(),
        );
    }
    let config = Config::read(config).map_err(|e| e.to_string())?;
    let server = connect(&config, &arguments.server)?;
    // The token works once, so everything else has to be right before.
    Identity::check_free(&config.state_dir).map_err(|e| e.to_string())?;
    let token = match arguments.token {
        Some(token) => token,
        None => {
            let mut token = String::new();
            let read = std::io::stdin().take(1000).read_to_string(&mut token);
            read.map_err(|e| format!("the token can't be read: {e}"))?;
            token
        }
    };
    let name = arguments.name.unwrap_or_else(|| {
        let system = rustix::system::uname();
        system.nodename().to_string_lossy().into_owned()
    });
    let machine = Machine::here(name.clone());
    let mut labels = vec![
        machine.os.to_ascii_lowercase(),
        machine.arch.to_ascii_lowercase(),
        "self-hosted".to_owned(),
    ];
    for label in arguments.labels {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    let mode = if arguments.host {
        Mode::Host
    } else {
        Mode::Container
    };
    let request = Register {
        token: Secret::new(token.trim()),
        name: name.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        labels: labels.clone(),
        mode,
        ephemeral: arguments.ephemeral,
        machine: this_machine(),
    };
    let registered = server.register(&request).map_err(|e| e.to_string())?;
    let identity = Identity {
        server: arguments.server,
        runner: registered.runner,
        name: name.clone(),
        credential: registered.credential,
        mode,
        ephemeral: arguments.ephemeral,
    };
    let kept = identity.write(&config.state_dir);
    kept.map_err(|e| format!("{e}. Remove the runner `{name}` on the server and try again."))?;
    println!(
        "Registered as `{name}` with the labels {}.",
        labels.join(", ")
    );
    println!("Start it with `slath-runner run`.");
    Ok(())
}

pub fn connect(config: &Config, url: &str) -> Result<Server, String> {
    let ca = match &config.ca_file {
        Some(path) => {
            let pem = std::fs::read(path);
            Some(pem.map_err(|e| format!("{}: {e}", path.display()))?)
        }
        None => None,
    };
    Server::new(url, ca.as_deref()).map_err(|e| e.to_string())
}
