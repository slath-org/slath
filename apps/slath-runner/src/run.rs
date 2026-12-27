// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner run`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use slath_runner_lib::config::{Config, Identity};
use slath_runner_lib::engine::{Engine, Kind};
use slath_runner_lib::git::Git;
use slath_runner_lib::job::Way;
use slath_runner_lib::space::Storage;
use slath_runner_lib::steps::Machine;
use slath_runner_lib::work::{Event, Runner};
use slath_runner_protocol::Mode;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::register::connect;

/// As GitHub names them, since workflows compare with that.
pub const OS: &str = if cfg!(target_os = "macos") {
    "macOS"
} else {
    "Linux"
};
pub const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "ARM64"
} else {
    "X64"
};

/// The image for jobs that name none.
const IMAGE: &str = "docker.io/library/debian:13";

pub fn run(config: &Path) -> Result<(), String> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let config = Config::read(config).map_err(|e| e.to_string())?;
    let identity = Identity::read(&config.state_dir).map_err(|e| e.to_string())?;
    let identity =
        identity.ok_or("this machine isn't a runner yet; run `slath-runner register`")?;
    let server = connect(&config, &identity.server)?.with_credential(identity.credential.clone());
    let helper = std::env::current_exe().map_err(|e| format!("where is this program? {e}"))?;
    let way = match identity.mode {
        Mode::Host => Way::Host {
            directory: config.state_dir.join("jobs"),
            helper,
        },
        Mode::Container => containers(&config, &identity, &helper)?,
    };
    let runner = Runner {
        server,
        mode: identity.mode,
        way,
        machine: Machine {
            name: identity.name.clone(),
            os: OS,
            arch: ARCH,
        },
        git: Git {
            server: identity.server.trim_end_matches('/').to_owned(),
            directory: config.state_dir.join("git"),
            ca_file: config.ca_file.clone(),
            keeps_copies: !identity.ephemeral,
        },
        jobs: if identity.ephemeral { 1 } else { config.jobs },
        is_ephemeral: identity.ephemeral,
    };
    let (sender, events) = channel();
    stop_on_signal(sender.clone())?;
    tracing::info!(
        name = identity.name,
        server = identity.server,
        "waiting for jobs"
    );
    let result = runner.run(&sender, &events);
    if identity.ephemeral && result.is_ok() {
        // The server has forgotten it, too.
        Identity::remove(&config.state_dir).map_err(|e| e.to_string())?;
    }
    result
}

fn containers(config: &Config, identity: &Identity, helper: &Path) -> Result<Way, String> {
    let (engine, version) = find_engine(config, &identity.runner)?;
    tracing::info!(version, "using {}", engine.kind);
    let layout = engine.layout().map_err(|e| e.to_string())?;
    let shares = layout.shares_images && !identity.ephemeral;
    let files = engine.stage(&config.state_dir, helper, shares);
    Ok(Way::Containers {
        engine,
        storage: Storage::new(layout.root),
        limits: config.limits(),
        files: files.map_err(|e| format!("{}: {e}", config.state_dir.display()))?,
        image: config
            .container
            .image
            .clone()
            .unwrap_or_else(|| IMAGE.to_owned()),
    })
}

/// The engine to use, and its version, which shows that it works.
pub fn find_engine(config: &Config, runner: &str) -> Result<(Engine, String), String> {
    let engine = |kind: Kind| {
        let program = match kind {
            Kind::Podman => "podman",
            Kind::Docker => "docker",
        };
        let engine = Engine::new(kind, PathBuf::from(program), runner)?;
        let version = engine.version()?;
        Ok::<_, slath_runner_lib::engine::Error>((engine, version))
    };
    match config.container.engine {
        Some(name) => engine(name.into()).map_err(|e| e.to_string()),
        None => engine(Kind::Podman)
            .or_else(|podman| {
                engine(Kind::Docker).map_err(|docker| format!("Podman: {podman}; Docker: {docker}"))
            })
            .map_err(|e| format!("no container engine works here. {e}")),
    }
}

/// Stops the jobs and the runner on Ctrl+C or when the system asks for it.
fn stop_on_signal(events: Sender<Event>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|e| e.to_string())?;
    let signals = {
        let _entered = runtime.enter();
        [SignalKind::interrupt(), SignalKind::terminate()].map(signal)
    };
    let [interrupt, terminate] = signals;
    let (mut interrupt, mut terminate) = (
        interrupt.map_err(|e| e.to_string())?,
        terminate.map_err(|e| e.to_string())?,
    );
    thread::spawn(move || {
        runtime.block_on(async {
            loop {
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = terminate.recv() => {}
                }
                if events.send(Event::Stop).is_err() {
                    break;
                }
            }
        });
    });
    Ok(())
}
