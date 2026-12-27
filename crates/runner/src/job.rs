// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! One job from start to finish: its container and services or its
//! directory, its steps, and that nothing of it is left.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use slath_runner_protocol::report::{End, JobResult};
use slath_runner_protocol::{Container, Job, Secret, Service, Task, Trust};
use slath_workflow::expr::Object;

use crate::engine::{self, Engine, HELPER, INSIDE, Limits, Staged};
use crate::git::Git;
use crate::log::Log;
use crate::place::{self, Place};
use crate::space::{self, Storage};
use crate::state::{Files, JobState};
use crate::steps::{self, Machine, Ports, SharedLog, Stop, Work, lock};
use crate::store::Store;

/// What a job on this machine sees of its environment.
const KEPT: [&str; 7] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "TZ",
    "USER",
    "LOGNAME",
    steps::TOOLS,
];

/// Where jobs run.
#[derive(Debug, Clone)]
pub enum Way {
    /// Each in containers of its own.
    Containers {
        engine: Engine,
        limits: Limits,
        files: Staged,
        /// For jobs that name none.
        image: String,
        storage: Storage,
    },
    /// On this machine, each in a directory of its own in here.
    Host { directory: PathBuf, helper: PathBuf },
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("{0}")]
    Engine(#[from] engine::Error),
    #[error("{0}")]
    Place(#[from] place::Error),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Said(String),
}

impl Way {
    /// Removes what a runner that was killed has left.
    pub fn clean(&self) -> Result<(), String> {
        match self {
            Self::Containers { engine, .. } => engine.remove_leftovers().map_err(|e| e.to_string()),
            Self::Host { directory, .. } => {
                remove(directory).map_err(|e| format!("{}: {e}", directory.display()))
            }
        }
    }

    /// Whether there's too little room for another job.
    pub fn is_full(&self) -> bool {
        match self {
            Self::Containers { storage, .. } => storage.is_full(),
            Self::Host { directory, .. } => Storage::new(directory.clone()).is_full(),
        }
    }

    /// Removes what a job has left after [`run`].
    pub fn clear(&self, task: &str) {
        let result = match self {
            Self::Containers { engine, .. } => engine.remove(task).map_err(|e| e.to_string()),
            Self::Host { directory, .. } => {
                remove(&directory.join(task)).map_err(|e| e.to_string())
            }
        };
        if let Err(e) = result {
            tracing::warn!(task, "can't remove what the job has left: {e}");
        }
    }
}

/// Runs a job. Whatever happens, it has an end, and none of its steps goes
/// on. What's left can be removed with [`Way::clear`] once the end is
/// reported, so that nobody waits for that.
pub fn run(
    task: &Task,
    way: &Way,
    (machine, git, store): (&Machine, &Git, Option<&dyn Store>),
    log: &SharedLog,
    stop: &Stop,
) -> End {
    let time = Duration::from_secs(task.limits.seconds);
    let now = Instant::now();
    let one = One {
        task,
        machine,
        git,
        store,
        log,
        stop,
        // A limit that is too far away for the clock is none.
        deadline: now
            .checked_add(time)
            .unwrap_or(now + Duration::from_secs(86_400)),
    };
    let result = match way {
        Way::Containers {
            engine,
            limits,
            files,
            image,
            storage,
        } => {
            let is_over = AtomicBool::new(false);
            let watch = || space::watch((engine, limits, storage), &task.id, &is_over);
            let result = thread::scope(|scope| {
                let watch = scope.spawn(watch);
                let result = one.in_containers(engine, limits, files, image);
                is_over.store(true, Ordering::Relaxed);
                // The job has only seen its container end.
                match watch.join() {
                    Ok(Some(why)) => Err(Error::Said(why)),
                    _ => result,
                }
            });
            // Something in there may still run.
            result.inspect_err(|_| way.clear(&task.id))
        }
        Way::Host { directory, helper } => one.on_host(&directory.join(&task.id), helper),
    };
    result.unwrap_or_else(|e| {
        let result = match e {
            Error::Engine(engine::Error::Cancelled) => JobResult::Cancelled,
            _ => JobResult::Error,
        };
        End {
            result,
            message: (result == JobResult::Error).then(|| e.to_string()),
            outputs: BTreeMap::new(),
        }
    })
}

/// Runs a job without steps in an image without files, so that it needs
/// no registry. Returns how long that took.
pub fn try_out(engine: &Engine, limits: &Limits, helper: &Path) -> Result<Duration, String> {
    const IMAGE: &str = "localhost/slath-runner-check";
    // Not where a runner that works right now has its own copy.
    let directory = tempfile::tempdir().map_err(|e| e.to_string())?;
    let id = format!("doctor-{}", std::process::id());
    let engine = &engine.of(&id).map_err(|e| e.to_string())?;
    let layout = engine.layout().map_err(|e| e.to_string())?;
    let files = engine.stage(directory.path(), helper, layout.shares_images);
    let files = files.map_err(|e| e.to_string())?;
    engine.make_empty_image(IMAGE).map_err(|e| e.to_string())?;
    let task = Task {
        id,
        trust: Trust::External,
        job: Job {
            id: "doctor".to_owned(),
            name: "doctor".to_owned(),
            container: None,
            services: Vec::new(),
            env: Vec::new(),
            outputs: Vec::new(),
            steps: Vec::new(),
        },
        contexts: BTreeMap::new(),
        secrets: BTreeMap::new(),
        token: Secret::new("there-is-none"),
        limits: slath_runner_protocol::Limits {
            seconds: 60,
            log_bytes: 1024 * 1024,
            output_bytes: 0,
            report_bytes: 1024 * 1024,
        },
        script_inputs: Vec::new(),
    };
    let way = Way::Containers {
        engine: engine.clone(),
        limits: limits.clone(),
        files,
        image: IMAGE.to_owned(),
        storage: Storage::new(directory.path().to_owned()),
    };
    let machine = Machine {
        name: String::new(),
        os: "",
        arch: "",
    };
    let git = Git {
        server: String::new(),
        directory: directory.path().to_owned(),
        ca_file: None,
        keeps_copies: false,
    };
    let log = Arc::new(Mutex::new(Log::new(&task)));
    let start = Instant::now();
    let end = run(&task, &way, (&machine, &git, None), &log, &Stop::default());
    way.clear(&task.id);
    let took = start.elapsed();
    let removed = engine.remove_image(IMAGE);
    if let Err(e) = removed.and_then(|()| engine.remove_leftovers()) {
        tracing::warn!("can't remove the images of this check: {e}");
    }
    match end.result {
        JobResult::Success => Ok(took),
        _ => Err(end.message.unwrap_or_default()),
    }
}

/// A container whose helper answers.
struct Started {
    client: Child,
    /// What the engine says about it, once it has ended.
    errors: JoinHandle<String>,
    place: Place,
}

struct One<'a> {
    task: &'a Task,
    machine: &'a Machine,
    git: &'a Git,
    store: Option<&'a dyn Store>,
    log: &'a SharedLog,
    stop: &'a Stop,
    deadline: Instant,
}

impl One<'_> {
    fn in_containers(
        &self,
        engine: &Engine,
        limits: &Limits,
        files: &Staged,
        image: &str,
    ) -> Result<End, Error> {
        let (id, job) = (&self.task.id, &self.task.job);
        let container = job.container.clone().unwrap_or_else(|| Container {
            image: image.to_owned(),
            env: Vec::new(),
        });
        engine.create_network(id)?;
        self.pull(engine, &container.image)?;
        // What the variables of services are computed from.
        let state = JobState::new(self.task, Object::default(), "", NoFiles);
        let state = state.map_err(Error::Said)?;
        let mut addresses = Vec::new();
        for service in &job.services {
            self.pull(engine, &service.image)?;
            let env = state.container_env(&service.env);
            let env = env.map_err(|e| Error::Said(format!("service `{}`: {e}", service.name)))?;
            let address = engine.start_service(id, service, &env, limits)?;
            addresses.push(address);
        }
        let start = |files: &Staged| self.start(engine, (&container, limits, files));
        let started = match (start(files), files.copied()) {
            // While Podman removes a container, another one that starts can
            // miss the image with the program. None of the job's steps has
            // run yet.
            (Err((Some(name), why)), Some(files)) => {
                tracing::warn!(task = id, "trying again with a copy of the program: {why}");
                engine.remove_containers([&*name])?;
                start(&files)
            }
            (started, _) => started,
        };
        let Started {
            mut client,
            errors,
            place,
        } = started.map_err(|(_, why)| why)?;
        let result = self
            .services(engine, limits, &place, &addresses)
            .and_then(|ports| {
                let helper = format!("{INSIDE}/{HELPER}");
                self.work(&place, (INSIDE.to_owned(), helper), ports)
            });
        // The container ends with it.
        drop(place);
        if let Err(Error::Place(place::Error::Gone)) = &result {
            return Err(gone(client, errors));
        }
        if !end(&mut client)
            && let Err(e) = engine.remove(id)
        {
            tracing::warn!(task = id, "can't stop the job's container: {e}");
        }
        result
    }

    /// Starts the container for the steps. If it was made but its helper
    /// doesn't answer, the error has its name.
    fn start(
        &self,
        engine: &Engine,
        (container, limits, files): (&Container, &Limits, &Staged),
    ) -> Result<Started, (Option<String>, Error)> {
        let start = || {
            let name = engine.create_job(&self.task.id, container, limits, files)?;
            Ok((engine.start_job(&name)?, name))
        };
        let (mut client, name) = start().map_err(|e: engine::Error| (None, e.into()))?;
        // It says why a container can't start.
        let errors = client.stderr.take();
        let errors = thread::spawn(move || {
            let mut text = String::new();
            let _ = errors.map(|errors| errors.take(64 * 1024).read_to_string(&mut text));
            text
        });
        match self.place(&mut client) {
            Ok(place) => Ok(Started {
                client,
                errors,
                place,
            }),
            Err(_) => Err((Some(name), gone(client, errors))),
        }
    }

    fn pull(&self, engine: &Engine, image: &str) -> Result<(), Error> {
        let start = Instant::now();
        let is_new = engine.pull(image, self.stop.until(self.deadline));
        if is_new.map_err(|e| match e {
            engine::Error::Cancelled => Error::Engine(e),
            e => Error::Said(format!("the image `{image}` can't be fetched: {e}")),
        })? {
            let took = start.elapsed().as_secs();
            lock(self.log).say(&format!("Fetched the image {image} in {took} s"));
        }
        Ok(())
    }

    /// Waits until the services are ready, and makes their ports available
    /// at `localhost`.
    fn services(
        &self,
        engine: &Engine,
        limits: &Limits,
        place: &Place,
        addresses: &[String],
    ) -> Result<Ports, Error> {
        let mut all = Vec::new();
        for (service, address) in self.task.job.services.iter().zip(addresses) {
            if let Some(health) = &service.health {
                let until = self.stop.until(self.deadline);
                let ready = engine.wait_for(&self.task.id, service, health, until);
                if let Err(e) = ready {
                    return Err(match e {
                        engine::Error::Ended(_) => self.ended(engine, service, limits),
                        e => {
                            self.show(engine, service);
                            e.into()
                        }
                    });
                }
            }
            let mut ports = Vec::new();
            for port in &service.ports {
                let to = format!("{address}:{}", port.inside).parse();
                let to = to.map_err(|_| self.ended(engine, service, limits))?;
                ports.push((port.inside, place.forward(*port, to)?));
            }
            all.push((service.name.clone(), ports));
        }
        Ok(all)
    }

    /// What a service that doesn't work has printed is the best hint.
    fn show(&self, engine: &Engine, service: &Service) {
        let said = engine.log_of(&self.task.id, service).unwrap_or_default();
        let mut log = lock(self.log);
        for line in said.lines() {
            log.say(&format!("{}: {line}", service.name));
        }
    }

    fn ended(&self, engine: &Engine, service: &Service, limits: &Limits) -> Error {
        self.show(engine, service);
        ended(service, limits)
    }

    fn on_host(&self, directory: &Path, helper: &Path) -> Result<End, Error> {
        let job = &self.task.job;
        if job.container.is_some() || !job.services.is_empty() {
            let why = "this runner works without containers, so it can't run a job with \
                `container` or `services`";
            return Err(Error::Said(why.to_owned()));
        }
        let mut private = std::fs::DirBuilder::new();
        private.recursive(true).mode(0o700).create(directory)?;
        let root = directory
            .to_str()
            .ok_or_else(|| Error::Said("the state directory isn't UTF-8".to_owned()))?;
        let program = helper.to_str();
        let program =
            program.ok_or_else(|| Error::Said("the runner's path isn't UTF-8".to_owned()))?;
        let mut command = Command::new(helper);
        command.arg("inside").env_clear().current_dir(directory);
        command.envs(
            KEPT.iter()
                .filter_map(|name| Some((name, std::env::var_os(name)?))),
        );
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        // Ctrl+C in a terminal reaches all of its group at once, but a job
        // that is cancelled still runs some of its steps.
        command.process_group(0);
        let mut client = command.spawn()?;
        let result = self
            .place(&mut client)
            .map_err(Error::from)
            .and_then(|place| self.work(&place, (root.to_owned(), program.to_owned()), Vec::new()));
        // Without its input, the helper ends everything that still runs.
        end(&mut client);
        result
    }

    fn place(&self, client: &mut Child) -> Result<Place, place::Error> {
        let (Some(orders), Some(answers)) = (client.stdin.take(), client.stdout.take()) else {
            return Err(place::Error::Gone);
        };
        let log = self.log.clone();
        Place::new(orders, answers, move |line| lock(&log).printed(line))
    }

    fn work(
        &self,
        place: &Place,
        (root, helper): (String, String),
        services: Ports,
    ) -> Result<End, Error> {
        place.make_directories(&root)?;
        let work = Work {
            task: self.task,
            place,
            log: self.log,
            machine: self.machine,
            git: self.git,
            store: self.store,
            helper,
            services,
            root,
            stop: self.stop,
            deadline: self.deadline,
        };
        Ok(work.run()?)
    }
}

/// Why a container isn't there anymore.
fn gone(mut client: Child, errors: JoinHandle<String>) -> Error {
    let _ = client.kill();
    let _ = client.wait();
    let errors = errors.join().unwrap_or_default();
    let why = errors.lines().rev().find(|line| !line.trim().is_empty());
    let why = why.unwrap_or("it may have used too much memory");
    Error::Said(format!("the job's container has ended: {why}"))
}

/// Most images of databases start as root and then change to a user of
/// their own, but they don't say what's wrong if they can't.
fn ended(service: &Service, limits: &Limits) -> Error {
    let hint = if limits.may_change_users {
        ""
    } else {
        ". If its image changes users at the start, that has to be allowed: with \
            `may_change_users` on a runner, with `--may-change-users` for `slath ci run`"
    };
    Error::Said(format!("the service `{}` has ended{hint}", service.name))
}

/// Waits for a helper whose input has ended, but not forever. Returns
/// whether it has ended by itself.
fn end(client: &mut Child) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if !matches!(client.try_wait(), Ok(None)) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = client.kill();
    let _ = client.wait();
    false
}

/// Removes a directory if it's there, also one in which a job has taken
/// away the right to change something, as some tools do.
fn remove(directory: &Path) -> io::Result<()> {
    let missing = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    match std::fs::remove_dir_all(directory) {
        Err(e) if missing(&e) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            make_writable(directory)?;
            std::fs::remove_dir_all(directory)
        }
        result => result,
    }
}

fn make_writable(directory: &Path) -> io::Result<()> {
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        // Not through a link: that could lead out of the directory.
        if entry.file_type()?.is_dir() {
            make_writable(&entry.path())?;
        }
    }
    Ok(())
}

/// Services start before there are any files.
struct NoFiles;

impl Files for NoFiles {
    fn hash(&self, _: &[String]) -> Result<String, String> {
        Err("`hashFiles` can only be used in steps".to_owned())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_04_a_directory_without_rights_is_removed() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("kept"), "").unwrap();
        let directory = tempfile::tempdir().unwrap().keep();
        let inner = directory.join("a/b");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("c"), "").unwrap();
        std::os::unix::fs::symlink(outside.path(), directory.join("a/link")).unwrap();
        for path in [&inner, &directory.join("a")] {
            let locked = std::fs::Permissions::from_mode(0o500);
            std::fs::set_permissions(path, locked).unwrap();
        }
        remove(&directory).unwrap();
        assert!(!directory.exists() && outside.path().join("kept").exists());
        remove(&directory).unwrap();
    }
}
