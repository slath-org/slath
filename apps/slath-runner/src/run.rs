// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner run`.

use std::fs::{File, TryLockError};
use std::io::IsTerminal;
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use slath_runner_lib::config::{Config, Identity};
use slath_runner_lib::engine::{self, IMAGE};
use slath_runner_lib::git::Git;
use slath_runner_lib::job::Way;
use slath_runner_lib::space::Storage;
use slath_runner_lib::steps::Machine;
use slath_runner_lib::work::{Event, Runner};
use slath_runner_protocol::{About, Containers, Mode};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::register::connect;

pub fn run(config: &Path) -> Result<(), String> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .init();
    let config = Config::read(config).map_err(|e| e.to_string())?;
    let identity = Identity::read(&config.state_dir).map_err(|e| e.to_string())?;
    let identity =
        identity.ok_or("this machine isn't a runner yet; run `slath-runner register`")?;
    let _only_one = only_one(&config.state_dir)?;
    let server = connect(&config, &identity.server)?.with_credential(identity.credential.clone());
    let helper = std::env::current_exe().map_err(|e| format!("where is this program? {e}"))?;
    let (way, containers) = match identity.mode {
        Mode::Host => {
            // Without symbolic links, since a program that asks where it is
            // gets a path without them, and compares it with the job's.
            let state = config.state_dir.canonicalize();
            let state = state.map_err(|e| format!("{}: {e}", config.state_dir.display()))?;
            let directory = state.join("jobs");
            (Way::Host { directory, helper }, None)
        }
        Mode::Container => {
            let (way, about) = containers(&config, &identity, &helper)?;
            (way, Some(about))
        }
    };
    let runner = Runner {
        server,
        mode: identity.mode,
        way,
        machine: Machine::here(identity.name.clone()),
        git: Git {
            server: identity.server.trim_end_matches('/').to_owned(),
            directory: config.state_dir.join("git"),
            ca_file: config.ca_file.clone(),
            keeps_copies: !identity.ephemeral,
        },
        is_ephemeral: identity.ephemeral,
        about: About {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            jobs: if identity.ephemeral { 1 } else { config.jobs },
            containers,
        },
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

/// Keeps a second process from working as the same runner. When it starts, a
/// runner removes what an earlier one left behind, which would be the
/// containers of the first one's jobs.
fn only_one(state: &Path) -> Result<File, String> {
    let path = state.join("running");
    let shown = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = File::create(&path).map_err(shown)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => {
            Err("this runner already works in another process; stop that one first".to_owned())
        }
        Err(TryLockError::Error(e)) => Err(shown(e)),
    }
}

fn containers(
    config: &Config,
    identity: &Identity,
    helper: &Path,
) -> Result<(Way, Containers), String> {
    let (engine, version) =
        engine::find(config.container.engine.map(Into::into), &identity.runner)?;
    tracing::info!(version, "using {}", engine.kind);
    let layout = engine.layout().map_err(|e| e.to_string())?;
    let engine = engine.with_server(&identity.server, &version, &layout);
    let shares = layout.shares_images && !identity.ephemeral;
    let files = engine.stage(&config.state_dir, helper, shares);
    let (limits, image) = (config.limits(), config.container.image.clone());
    engine.can_give(&layout, &limits)?;
    let image = image.unwrap_or_else(|| IMAGE.to_owned());
    let about = Containers {
        engine: engine.kind.to_string(),
        version,
        is_rootless: layout.is_rootless,
        image: image.clone(),
        memory_bytes: limits.memory_bytes,
        cpu_millis: limits.cpu_millis,
        processes: limits.processes,
        disk_bytes: limits.disk_bytes,
        may_change_users: limits.may_change_users,
        may_build_images: limits.may_build_images,
    };
    let way = Way::Containers {
        engine,
        storage: Storage::new(layout.root),
        limits,
        files: files.map_err(|e| format!("{}: {e}", config.state_dir.display()))?,
        image,
    };
    Ok((way, about))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_works_in_one_process_at_a_time() {
        let state = tempfile::tempdir().unwrap();
        let first = only_one(state.path()).unwrap();
        let second = only_one(state.path()).unwrap_err();
        assert!(
            second.contains("already works in another process"),
            "{second}"
        );
        drop(first);
        only_one(state.path()).unwrap();
    }
}
