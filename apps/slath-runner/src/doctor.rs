// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner doctor`: finds out why a runner doesn't work before a job
//! does. Each finding has a code that stays the same. It leaves nothing
//! behind, takes no job, and prints no secrets.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;

use clap::{Args, ValueEnum};
use serde_json::{Value, json};
use slath_runner_lib::client::{self, Server};
use slath_runner_lib::config::{Config, HAS_CONTAINERS, Identity, machine_memory};
use slath_runner_lib::space::{self, GIB};
use slath_runner_lib::{engine, git, job};
use slath_runner_protocol::{Check, CheckStatus, Checks, Mode};

use crate::apart;
use crate::register::connect;

#[derive(Args)]
pub struct Arguments {
    /// `json` is for scripts
    #[arg(long, value_enum, default_value_t)]
    output: Output,
}

#[derive(Clone, Copy, Default, PartialEq, ValueEnum)]
enum Output {
    #[default]
    Text,
    Json,
}

struct Finding {
    code: &'static str,
    status: CheckStatus,
    detail: String,
    /// What to do; empty if all is well.
    fix: &'static str,
}

#[derive(Default)]
struct Findings(Vec<Finding>);

impl Findings {
    fn add(&mut self, code: &'static str, status: CheckStatus, detail: String, fix: &'static str) {
        self.0.push(Finding {
            code,
            status,
            detail,
            fix,
        });
    }

    fn ok(&mut self, code: &'static str, detail: String) {
        self.add(code, CheckStatus::Ok, detail, "");
    }

    fn warn(&mut self, code: &'static str, detail: String, fix: &'static str) {
        self.add(code, CheckStatus::Warn, detail, fix);
    }

    fn fail(&mut self, code: &'static str, detail: String, fix: &'static str) {
        self.add(code, CheckStatus::Fail, detail, fix);
    }

    /// What the server may know: no paths and names of this machine.
    fn told(&self) -> Checks {
        let checks = self.0.iter().map(|finding| Check {
            code: finding.code.to_owned(),
            status: finding.status,
        });
        Checks {
            checks: checks.collect(),
        }
    }

    fn count(&self, status: CheckStatus) -> usize {
        self.0.iter().filter(|f| f.status == status).count()
    }
}

/// Fails if something is wrong; warnings don't count.
pub fn doctor(config: &Path, arguments: &Arguments) -> ExitCode {
    let mut found = Findings::default();
    let server = examine(config, &mut found);
    if let Some(server) = server {
        // For the runner's page there. It knows the runner, so this works,
        // and an older one has no such page.
        let _ = server.tell_checks(&found.told());
    }
    let failed = found.count(CheckStatus::Fail);
    if arguments.output == Output::Json {
        let checks = found.0.iter().map(|finding| {
            json!({
                "code": finding.code, "status": finding.status,
                "detail": finding.detail, "fix": finding.fix,
            })
        });
        let checks: Vec<Value> = checks.collect();
        println!("{}", json!({"ok": failed == 0, "checks": checks}));
    } else {
        for finding in &found.0 {
            let mark = match finding.status {
                CheckStatus::Ok => "ok  ",
                CheckStatus::Warn => "WARN",
                CheckStatus::Fail => "FAIL",
            };
            println!("{mark} {:<18} {}", finding.code, finding.detail);
            if !finding.fix.is_empty() {
                println!("     {:<18} fix: {}", "", finding.fix);
            }
        }
        let warnings = found.count(CheckStatus::Warn);
        println!("{failed} problem(s), {warnings} warning(s)");
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Returns the server if it knows this runner.
fn examine(path: &Path, found: &mut Findings) -> Option<Server> {
    let config = match Config::read(path) {
        Ok(config) => config,
        Err(e) => {
            // Nothing else can be said without it.
            found.fail("config.valid", e.to_string(), "correct the file");
            return None;
        }
    };
    let detail = if path.exists() {
        path.display().to_string()
    } else {
        format!("no {}, so everything is as usual", path.display())
    };
    found.ok("config.valid", detail);

    let identity = registration(&config, found);
    let server = identity.as_ref();
    let server = server.and_then(|identity| server_of(&config, identity, found));
    let is_next_to_server = server.as_ref().is_some_and(|(_, is_next)| *is_next);
    let server = server.map(|(server, _)| server);
    match git::version() {
        Ok(version) => found.ok("git.works", version),
        Err(why) => found.fail(
            "git.works",
            why,
            "install Git; the runner checks out code with it",
        ),
    }
    let mut storage = vec![config.state_dir.clone()];
    if !HAS_CONTAINERS || identity.as_ref().is_some_and(|i| i.mode == Mode::Host) {
        if rustix::process::getuid().is_root() {
            found.warn(
                "host.user",
                "jobs run as root on this machine itself".to_owned(),
                "run the runner as a user of its own",
            );
        }
    } else {
        let identity = identity.as_ref();
        storage.extend(containers(&config, identity, is_next_to_server, found));
    }
    if let (true, Some(identity)) = (is_next_to_server, &identity) {
        next_to_server(identity.mode, found);
    }
    disks(&storage, found);
    server
}

fn registration(config: &Config, found: &mut Findings) -> Option<Identity> {
    const CODE: &str = "runner.registered";
    let identity = match Identity::read(&config.state_dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => {
            found.warn(
                CODE,
                "this machine isn't a runner yet".to_owned(),
                "make a registration token on the server and run `slath-runner register`",
            );
            return None;
        }
        Err(e) => {
            let fix = "run this as the user that the runner runs as, or register again";
            found.fail(CODE, e.to_string(), fix);
            return None;
        }
    };
    let place = match identity.mode {
        Mode::Container => "in containers",
        Mode::Host => "on this machine itself",
    };
    let (name, server) = (&identity.name, &identity.server);
    let detail = format!("`{name}` for {server}; jobs run {place}");
    found.ok(CODE, detail);
    if let Some(path) = Identity::exposed(&config.state_dir) {
        let detail = format!("other users can get at {}", path.display());
        let fix = "allow only the runner's user: `chmod -R go= <directory>`, then register again \
            if somebody may have read the credential";
        found.fail("runner.private", detail, fix);
    }
    Some(identity)
}

/// Asks the server whether it knows this runner, and whether it's on the same
/// machine.
fn server_of(config: &Config, identity: &Identity, found: &mut Findings) -> Option<(Server, bool)> {
    const REACHABLE: &str = "server.reachable";
    let network = "check the address, the network, and this machine's clock, which certificates \
        depend on; for a certificate of your own, set `ca_file`";
    let server = match connect(config, &identity.server) {
        Ok(server) => server.with_credential(identity.credential.clone()),
        Err(why) => {
            found.fail(REACHABLE, why, network);
            return None;
        }
    };
    match server.check() {
        Ok(is_next_to_server) => {
            found.ok(REACHABLE, "it knows this runner".to_owned());
            return Some((server, is_next_to_server));
        }
        Err(e @ client::Error::Version(_)) => found.fail(
            "server.version",
            e.to_string(),
            "update the older one of the two",
        ),
        Err(e @ client::Error::NotKnown(_)) => found.fail(
            "server.credential",
            e.to_string(),
            "somebody may have deleted the runner there; if so, remove `runner.json` from the \
             state directory and register again",
        ),
        Err(e) => found.fail(REACHABLE, e.to_string(), network),
    }
    None
}

/// On the server's machine, a container isn't enough: whoever breaks out of
/// it must not get at Slath either.
fn next_to_server(mode: Mode, found: &mut Findings) {
    const CODE: &str = "server.apart";
    const BOTH: &str = "Slath runs on this machine, too";
    if mode == Mode::Host {
        let fix = "register again without `--host`, so that jobs run in containers, or use \
            another machine";
        let detail = format!("{BOTH}, and nothing keeps the jobs from it, so it gets none");
        found.fail(CODE, detail, fix);
        return;
    }
    let is_root = |f: &Finding| f.code == "engine.rootless" && f.status != CheckStatus::Ok;
    match apart::problem(found.0.iter().any(is_root)) {
        Some(why) => {
            let fix = "give the runner a user of its own that isn't in the group of Docker, and \
                use Podman there; or use another machine, which can be a virtual one";
            found.fail(CODE, format!("{BOTH}, and {why}"), fix);
        }
        None => found.ok(CODE, format!("{BOTH}, but this user can't get at it")),
    }
}

/// Looks at the engine and starts a container. Returns where the engine
/// keeps its files.
fn containers(
    config: &Config,
    identity: Option<&Identity>,
    is_next_to_server: bool,
    found: &mut Findings,
) -> Option<std::path::PathBuf> {
    let limits = config.limits();
    let used = limits.memory_bytes.saturating_mul(config.jobs.into());
    let detail = format!(
        "{} job(s) at once; each container up to {:.1} GiB of memory, {:.1} processors, {} processes",
        config.jobs,
        limits.memory_bytes as f64 / GIB,
        limits.cpu_millis as f64 / 1000.0,
        limits.processes
    );
    if used > machine_memory() {
        let fix = "lower `jobs` or `container.memory_mib`: together they can use more memory \
            than there is, and the system would end some of them";
        found.warn("limits.memory", detail, fix);
    } else if is_next_to_server && used > machine_memory() / 4 * 3 {
        let fix = "lower `jobs` or `container.memory_mib`, so that Slath always has at least a \
            quarter of this machine's memory";
        found.warn("limits.memory", detail, fix);
    } else {
        found.ok("limits.memory", detail);
    }

    let runner = identity.map_or("doctor", |i| &i.runner);
    let (engine, version) = match engine::find(config.container.engine.map(Into::into), runner) {
        Ok(engine) => engine,
        Err(why) => {
            let fix = "install Podman or Docker, and see that this user can use it";
            found.fail("engine.works", why, fix);
            return None;
        }
    };
    found.ok("engine.works", format!("{} {version}", engine.kind));
    let layout = engine.layout();
    let engine = match (&layout, identity) {
        (Ok(layout), Some(identity)) => engine.with_server(&identity.server, &version, layout),
        _ => engine,
    };
    match &layout {
        Ok(layout) if layout.is_rootless => {
            found.ok("engine.rootless", "containers run without root".to_owned());
        }
        Ok(_) => found.warn(
            "engine.rootless",
            "the engine runs as root, so a mistake in it would give a job this machine".to_owned(),
            "use Podman as a user of its own, or Docker's rootless mode",
        ),
        Err(e) => found.fail(
            "engine.rootless",
            e.to_string(),
            "see that the engine works",
        ),
    }
    if let (Ok(layout), true) = (&layout, limits.may_build_images) {
        match engine.can_give(layout, &limits) {
            Ok(()) => found.ok("engine.images", "jobs can build images".to_owned()),
            Err(why) => {
                let fix = "use Podman as a user of its own, or remove `container.may_build_images`";
                found.fail("engine.images", why, fix);
            }
        }
    }
    // Otherwise it needs the shared libraries of each image.
    if cfg!(target_feature = "crt-static") {
        let helper = std::env::current_exe().map_err(|e| e.to_string());
        match helper.and_then(|helper| job::try_out(&engine, &limits, &helper)) {
            Ok(took) => {
                let detail = format!("one starts and ends in {:.1} s", took.as_secs_f64());
                found.ok("engine.container", detail);
            }
            Err(why) => {
                let fix = if why.contains("nftables") {
                    "load the kernel's modules for nftables, which Podman's networks need, or \
                     set another `firewall_driver` in its `containers.conf`"
                } else {
                    "see that the engine can start one for this user, with a network of its own"
                };
                let detail = format!("a container can't be started: {why}");
                found.fail("engine.container", detail, fix);
            }
        }
    } else {
        found.warn(
            "engine.container",
            "this build needs shared libraries, so it can't run in every image".to_owned(),
            "use the released program",
        );
    }
    let storage = layout.ok()?.root;
    let (free, most) = (space::free(&storage)?, limits.disk_bytes);
    let detail = format!("each job may write up to {:.1} GiB", most as f64 / GIB);
    if free < most.saturating_mul(config.jobs.into()) {
        let fix = "make room, or lower `jobs` or `container.disk_mib`: together they can write \
            more than is free, and the runner would end them";
        found.warn("limits.disk", detail, fix);
    } else {
        found.ok("limits.disk", detail);
    }
    Some(storage)
}

/// Looks at the free space, once for each file system.
fn disks(paths: &[std::path::PathBuf], found: &mut Findings) {
    let mut seen = Vec::new();
    for path in paths {
        let there = path.ancestors().find(|path| path.exists());
        let Some((there, device)) =
            there.and_then(|path| Some((path, path.metadata().ok()?.dev())))
        else {
            continue;
        };
        if seen.contains(&device) {
            continue;
        }
        seen.push(device);
        let Some(free) = space::free(there) else {
            continue;
        };
        let free = free as f64 / GIB;
        let detail = format!("{free:.1} GiB free at {}", path.display());
        let fix = "make room, or move it to a larger disk; images and jobs need it";
        match free {
            ..2.0 => found.fail("disk.low", detail, fix),
            ..10.0 => found.warn("disk.low", detail, fix),
            _ => found.ok("disk.low", detail),
        }
    }
}
