// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The container engine, Podman or Docker, through its command line.
//!
//! A job says which images it wants, what its services are called, and
//! which variables they get. Everything else is decided here. What comes
//! from a job is checked again before it's passed on, and its variables go
//! through standard input: in the environment of the engine's own program,
//! one such as `LD_PRELOAD` would run code on this machine.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use slath_runner_protocol::{Container, Health, Service};
use slath_workflow::image::full_name;

use crate::state::Pairs;
use crate::steps::lock;

/// Where a container has the helper, the workspace, and the home directory.
pub const INSIDE: &str = "/slath";

/// Which runner a container or network belongs to.
const RUNNER: &str = "org.slath.runner";
/// Which of its tasks.
const TASK: &str = "org.slath.task";

/// How much of what the engine prints is kept.
const MOST_OUTPUT: u64 = 1024 * 1024;

const LOOK: Duration = Duration::from_millis(10);

/// The helper's name in [`INSIDE`].
pub const HELPER: &str = "slath-runner";

/// Of tar archives.
const BLOCK: usize = 512;
const END_OF_ARCHIVE: usize = 2 * BLOCK;

/// For calls that only take long if something is wrong.
const SOON: Duration = Duration::from_secs(60);

/// How often removing containers is tried. On a busy machine, processes can
/// take longer to end than Podman waits after it has killed them.
const REMOVALS: u32 = 6;
const BETWEEN_REMOVALS: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Podman,
    Docker,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Podman => "Podman",
            Self::Docker => "Docker",
        })
    }
}

/// What a container may use of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub memory_bytes: u64,
    /// In thousandths of a processor.
    pub cpu_millis: u64,
    pub processes: u32,
    /// For all containers of a job together. See [`crate::space`].
    pub disk_bytes: u64,
    /// Lets root in the container change owners and become other users
    /// there. Package managers do that, and most images of databases when
    /// they start. Without it, a container has no capabilities at all.
    pub may_change_users: bool,
    /// Lets root in the container make a user namespace with users of its
    /// own, and change its root directory there. Buildah needs no more than
    /// that to build an image. See [`Engine::can_give`].
    pub may_build_images: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} can’t be started: {1}")]
    Program(String, io::Error),
    /// In the engine's own words.
    #[error("{0}")]
    Said(String),
    #[error("{0} took too long")]
    TooLong(String),
    #[error("cancelled")]
    Cancelled,
    #[error("the service `{0}` has ended")]
    Ended(String),
    #[error("`{0}` isn’t the name of an image")]
    Image(String),
    /// The server checks these, so one of both sides is wrong.
    #[error("the server sent something that can’t be: {0}")]
    Refused(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// What ends a call before the engine is done.
#[derive(Debug, Clone, Copy)]
pub struct Until<'a> {
    pub deadline: Instant,
    pub cancelled: &'a AtomicBool,
}

/// What each job's container gets, from [`Engine::stage`]: the helper, in a
/// directory where every user may make more.
#[derive(Debug, Clone)]
pub struct Staged {
    directory: PathBuf,
    /// The name of an image with the same, if containers can share one.
    /// It's locked while it's made.
    image: Option<Arc<Mutex<String>>>,
}

impl Staged {
    /// The same, but copied into the container. Nothing if it's that
    /// already.
    pub fn copied(&self) -> Option<Self> {
        self.image.as_ref()?;
        Some(Self {
            directory: self.directory.clone(),
            image: None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Engine {
    pub kind: Kind,
    program: PathBuf,
    /// Stands at everything that this runner makes, so that it finds its
    /// own things again and nothing else.
    runner: String,
    /// The server's name, if containers don't get to this machine by its
    /// address.
    server: Option<String>,
}

/// How an engine is set up, and keeps images and containers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
    /// Whether containers run without root's rights on this machine.
    pub is_rootless: bool,
    /// Whether an image can be put into containers. Podman takes no time
    /// for that, but half a second to copy files. Each container has
    /// changes of its own, which only one way of storing them can keep
    /// apart.
    pub shares_images: bool,
}

/// The image for jobs that name none.
pub const IMAGE: &str = "docker.io/library/debian:13";

/// The engine to use, and its version, which shows that it works: this
/// one, or else the first that's there.
pub fn find(kind: Option<Kind>, runner: &str) -> Result<(Engine, String), String> {
    let engine = |kind: Kind| {
        let program = match kind {
            Kind::Podman => "podman",
            Kind::Docker => "docker",
        };
        let engine = Engine::new(kind, PathBuf::from(program), runner)?;
        let version = engine.version()?;
        Ok::<_, Error>((engine, version))
    };
    match kind {
        Some(kind) => engine(kind).map_err(|e| e.to_string()),
        None => engine(Kind::Podman)
            .or_else(|podman| {
                engine(Kind::Docker).map_err(|docker| format!("Podman: {podman}; Docker: {docker}"))
            })
            .map_err(|e| format!("no container engine works here. {e}")),
    }
}

impl Engine {
    /// `runner` is the ID that the server gave this runner.
    pub fn new(kind: Kind, program: PathBuf, runner: &str) -> Result<Self, Error> {
        Ok(Self {
            kind,
            program,
            runner: checked(runner)?.to_owned(),
            server: None,
        })
    }

    /// Lets jobs reach the server if it's on this machine, too. Podman gives
    /// the networks of containers the machine's own address, so with that they
    /// would only find themselves. Since version 5.3, it has another one for the
    /// machine.
    #[must_use]
    pub fn with_server(mut self, url: &str, version: &str, layout: &Layout) -> Self {
        let mut numbers = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
        let version = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
        if self.kind == Kind::Podman && layout.is_rootless && version >= (5, 3) {
            self.server = name_in(url);
        }
        self
    }

    /// The same engine, but for a runner of its own.
    pub(crate) fn of(&self, runner: &str) -> Result<Self, Error> {
        Ok(Self {
            runner: checked(runner)?.to_owned(),
            ..self.clone()
        })
    }

    /// The engine's version, which also shows that it works.
    pub fn version(&self) -> Result<String, Error> {
        let format = match self.kind {
            Kind::Podman => "{{.Client.Version}}",
            Kind::Docker => "{{.Server.Version}}",
        };
        self.soon(["version", "--format", format])
    }

    /// How the engine is set up.
    pub fn layout(&self) -> Result<Layout, Error> {
        // Podman takes a second to answer, so it's asked only once.
        let format = match self.kind {
            Kind::Podman => {
                "{{.Host.Security.Rootless}}\n{{.Store.GraphDriverName}}\n{{.Store.GraphRoot}}"
            }
            Kind::Docker => "{{json .SecurityOptions}}\n{{.Driver}}\n{{.DockerRootDir}}",
        };
        let said = self.soon(["info", "--format", format])?;
        let mut lines = said.lines();
        let mut next = || lines.next().unwrap_or_default();
        let (security, driver, root) = (next(), next(), next());
        Ok(Layout {
            root: PathBuf::from(root),
            is_rootless: match self.kind {
                Kind::Podman => security == "true",
                Kind::Docker => security.contains("name=rootless"),
            },
            shares_images: self.kind == Kind::Podman && driver == "overlay",
        })
    }

    /// Whether containers can have what `limits` lets them do, or why not.
    pub fn can_give(&self, layout: &Layout, limits: &Limits) -> Result<(), String> {
        if !limits.may_build_images || self.kind == Kind::Podman && layout.is_rootless {
            return Ok(());
        }
        // Docker lets no container make a user namespace. As root, what a
        // job may do for its images would be a right on the machine.
        Err("jobs can only build images with Podman without root’s rights".to_owned())
    }

    /// Makes an image with nothing in it, without asking any registry.
    pub(crate) fn make_empty_image(&self, image: &str) -> Result<(), Error> {
        self.import(image, "empty=true", &[0; END_OF_ARCHIVE])
    }

    /// Makes an image from a tar archive.
    fn import(&self, image: &str, label: &str, archive: &[u8]) -> Result<(), Error> {
        let cancelled = AtomicBool::new(false);
        let label = format!("LABEL {label}");
        let arguments = ["import", "--change", &label, "-", &whole(image)?];
        self.call(arguments, archive, soon(&cancelled))?;
        Ok(())
    }

    fn has_image(&self, image: &str) -> bool {
        self.soon(["image", "inspect", "--format", "{{.Id}}", image])
            .is_ok()
    }

    pub(crate) fn remove_image(&self, image: &str) -> Result<(), Error> {
        self.soon(["image", "rm", &whole(image)?])?;
        Ok(())
    }

    /// Makes the network that a task's containers share, and that nothing
    /// else is in.
    pub fn create_network(&self, task: &str) -> Result<(), Error> {
        let [of_runner, of_task] = self.labels(task)?;
        let name = name(task);
        self.soon(["network", "create", &of_runner, &of_task, &name])?;
        Ok(())
    }

    /// Fetches an image unless it's here already. Returns whether it was
    /// fetched.
    pub fn pull(&self, image: &str, until: Until<'_>) -> Result<bool, Error> {
        let image = whole(image)?;
        if self.has_image(&image) {
            return Ok(false);
        }
        self.call(["pull", "--quiet", &image], &[], until)?;
        Ok(true)
    }

    /// Prepares what goes into each job's container, once per start of the
    /// runner. If `shares`, containers get it as an image, which isn't
    /// worth the time for only one job.
    pub fn stage(&self, in_directory: &Path, helper: &Path, shares: bool) -> Result<Staged, Error> {
        let directory = in_directory.join(INSIDE.trim_start_matches('/'));
        let mode = std::fs::Permissions::from_mode;
        std::fs::create_dir_all(&directory)?;
        // An image may have a user of its own, whose helper makes
        // directories there but can't replace the program. Docker would
        // leave directories made here to a user of this machine, and Git
        // refuses to work in one that belongs to somebody else.
        std::fs::set_permissions(&directory, mode(0o1777))?;
        // Another name first, since a copy that runs can't be written to.
        let (new, to) = (directory.join("new"), directory.join(HELPER));
        std::fs::copy(helper, &new)?;
        std::fs::set_permissions(&new, mode(0o755))?;
        std::fs::rename(new, to)?;
        if shares {
            self.remove_older_images(&directory);
        }
        Ok(Staged {
            directory,
            image: shares.then(|| Arc::new(Mutex::new(self.own_image()))),
        })
    }

    /// A runner that's registered again gets another ID, and with it another
    /// image. Those from before belong to the same directory, and nobody else
    /// would ever remove them.
    fn remove_older_images(&self, directory: &Path) {
        let filter = format!("label={}", made_for(directory));
        let format = "{{.Repository}}:{{.Tag}}";
        let arguments = ["images", "--filter", &filter, "--format", format];
        let found = self.soon(arguments).unwrap_or_default();
        for image in found.lines().filter(|i| *i != self.own_image()) {
            if let Err(e) = self.remove_image(image) {
                tracing::warn!("can't remove the old image {image}: {e}");
            }
        }
    }

    fn own_image(&self) -> String {
        format!("localhost/slath-runner:{}", self.runner)
    }

    /// The image to put into containers. It's made for the first job, and
    /// again if somebody has cleaned up. Without one, the files are copied.
    fn shared(&self, files: &Staged) -> Option<String> {
        let image = lock(files.image.as_ref()?);
        if !self.has_image(&image) {
            let helper = std::fs::read(files.directory.join(HELPER));
            let made = helper.map_err(Error::from);
            let label = made_for(&files.directory);
            let made = made
                .and_then(|helper| self.import(&image, &label, &archive(&helper, &self.runner)));
            if let Err(e) = made {
                tracing::warn!("can't make the image {image}: {e}");
                return None;
            }
        }
        Some(image.clone())
    }

    /// Makes the container for the steps of a job. The job's own variables
    /// aren't in it: the helper gets them for each step.
    pub fn create_job(
        &self,
        task: &str,
        container: &Container,
        limits: &Limits,
        files: &Staged,
    ) -> Result<String, Error> {
        let name = name(task);
        let image = whole(&container.image)?;
        let mut arguments = self.create(task, &name, limits)?;
        // What's mounted there is a layer on top of the image's. Buildah puts
        // one more on the workspace, and the kernel takes only two.
        let shared = match limits.may_build_images {
            true => None,
            false => self.shared(files),
        };
        if let Some(shared) = &shared {
            let mount = format!("--mount=type=image,source={shared},destination={INSIDE},rw=true");
            arguments.push(mount.into());
        }
        // The engine keeps no log of what the helper says.
        arguments.extend(["--interactive", "--log-driver", "none"].map(OsString::from));
        let helper = format!("{INSIDE}/{HELPER}");
        arguments.extend(["--entrypoint", &helper, "--", &image, "inside"].map(OsString::from));
        self.soon(arguments)?;
        if shared.is_none() {
            let to = format!("{name}:/");
            self.soon([
                OsStr::new("cp"),
                files.directory.as_os_str(),
                OsStr::new(&to),
            ])?;
        }
        Ok(name)
    }

    /// Starts a job's container, with the helper's standard input and
    /// output. The container ends when the input does.
    pub fn start_job(&self, name: &str) -> Result<Child, Error> {
        let mut command = self.command(["start", "--attach", "--interactive", name]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        self.spawn(command)
    }

    /// Starts a service, which the job finds under its name. Returns its
    /// address in the task's network.
    pub fn start_service(
        &self,
        task: &str,
        service: &Service,
        env: &Pairs,
        limits: &Limits,
    ) -> Result<String, Error> {
        let name = service_name(task, service)?;
        let image = whole(&service.image)?;
        // Only the job itself builds images.
        let limits = Limits {
            may_build_images: false,
            ..limits.clone()
        };
        let mut arguments = self.create(task, &name, &limits)?;
        let options = ["--network-alias", &service.name, "--env-file", "/dev/stdin"];
        arguments.extend(options.map(OsString::from));
        // So that a service that prints a lot doesn't fill the disk.
        arguments.extend(["--log-driver", self.log_driver()].map(OsString::from));
        arguments.extend(["--log-opt", "max-size=10m"].map(OsString::from));
        arguments.extend(["--", &image].map(OsString::from));
        let cancelled = AtomicBool::new(false);
        self.call(arguments, env_file(env)?.as_bytes(), soon(&cancelled))?;
        self.soon(["start", &name])?;
        let format = "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}";
        self.soon(["inspect", "--format", format, &name])
    }

    /// Waits until a service says that it's ready.
    pub fn wait_for(
        &self,
        task: &str,
        service: &Service,
        health: &Health,
        until: Until<'_>,
    ) -> Result<(), Error> {
        let name = service_name(task, service)?;
        let ms = |ms: Option<u64>, usual| Duration::from_millis(ms.unwrap_or(usual));
        // What Docker takes if nothing is said.
        let interval = ms(health.interval_ms, 30_000);
        let timeout = ms(health.timeout_ms, 30_000);
        let start = ms(health.start_period_ms, 0);
        let tries = interval.saturating_mul(health.retries.unwrap_or(3));
        let give_up = Instant::now()
            .checked_add(start.saturating_add(tries))
            .map_or(until.deadline, |end| end.min(until.deadline));
        loop {
            let deadline = Instant::now().checked_add(timeout);
            let one = Until {
                deadline: deadline.map_or(give_up, |end| end.min(give_up)),
                ..until
            };
            let check = ["exec", &name, "/bin/sh", "-c", &health.command];
            let error = match self.call(check, &[], one) {
                Ok(_) => return Ok(()),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => error,
            };
            let state = self.soon(["inspect", "--format", "{{.State.Running}}", &name])?;
            if state != "true" {
                return Err(Error::Ended(service.name.clone()));
            }
            if Instant::now() >= give_up {
                let why = format!("the service `{}` isn’t ready: {error}", service.name);
                return Err(Error::Said(why));
            }
            // Looking more often than asked for starts the job sooner.
            let left = give_up.saturating_duration_since(Instant::now());
            pause(interval.min(Duration::from_secs(1)).min(left), until)?;
        }
    }

    /// The last lines that a service has printed.
    pub fn log_of(&self, task: &str, service: &Service) -> Result<String, Error> {
        let name = service_name(task, service)?;
        let mut command = self.command(["logs", "--tail", "50", &name]);
        let (output, input) = io::pipe()?;
        command.stdout(input.try_clone()?).stderr(input);
        let mut child = self.spawn(command)?;
        let text = keep(output);
        let _ = child.wait()?;
        Ok(text)
    }

    /// How much the containers of a task have written. What is in volumes
    /// that an image declares isn't in it: the engines don't say how much
    /// that is, or only for people and slowly.
    pub(crate) fn written(&self, task: &str, until: Until<'_>) -> Result<u64, Error> {
        let [_, of_task] = self.labels(task)?;
        let containers = self.containers(&of_task, until)?;
        if containers.is_empty() {
            return Ok(0);
        }
        let arguments = ["container", "inspect", "--size", "--format", "{{.SizeRw}}"];
        let arguments = arguments.into_iter().chain(containers.lines());
        let sizes = self.call(arguments, &[], until)?;
        let sizes = sizes.lines().map(|size| size.trim().parse::<u64>());
        sizes
            .sum::<Result<_, _>>()
            .map_err(|_| Error::Said("the engine doesn’t know the size of a container".to_owned()))
    }

    /// The containers of this runner that have a label, too.
    fn containers(&self, label: &str, until: Until<'_>) -> Result<String, Error> {
        let [own, filter] = self.filters(label);
        self.call(["ps", "--all", "--quiet", &own, &filter], &[], until)
    }

    /// Both have to fit, whichever is asked for.
    fn filters(&self, label: &str) -> [String; 2] {
        let filter = label.replacen("--label=", "--filter=label=", 1);
        [format!("--filter=label={RUNNER}={}", self.runner), filter]
    }

    /// Removes everything of one task.
    pub fn remove(&self, task: &str) -> Result<(), Error> {
        let [_, of_task] = self.labels(task)?;
        self.remove_all(&of_task)
    }

    /// Removes everything of this runner's tasks, for the time before the
    /// first one. After a crash, something can be left.
    pub fn remove_leftovers(&self) -> Result<(), Error> {
        self.remove_all(&format!("--label={RUNNER}={}", self.runner))?;
        // It may be from an older version.
        let image = self.own_image();
        if self.kind == Kind::Podman && self.has_image(&image) {
            self.remove_image(&image)?;
        }
        Ok(())
    }

    fn remove_all(&self, label: &str) -> Result<(), Error> {
        let not_cancelled = AtomicBool::new(false);
        let mut left = self.containers(label, soon(&not_cancelled))?;
        let mut tries = 0;
        while !left.is_empty() {
            let removed = self.remove_containers(left.lines());
            let Err(e) = removed else { break };
            // Podman complains if somebody has removed an image that was in
            // a container, but it does remove the container.
            left = self.containers(label, soon(&not_cancelled))?;
            tries += 1;
            if !left.is_empty() {
                if tries == REMOVALS {
                    return Err(e);
                }
                tracing::debug!("trying again to remove containers: {e}");
                std::thread::sleep(BETWEEN_REMOVALS);
            }
        }
        let [own, filter] = self.filters(label);
        let networks = self.soon(["network", "ls", "--quiet", &own, &filter])?;
        let mut arguments = vec!["network", "rm"];
        arguments.extend(networks.lines());
        if arguments.len() > 2 {
            self.soon(arguments)?;
        }
        Ok(())
    }

    pub fn remove_containers<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), Error> {
        let mut arguments = vec!["rm", "--force", "--volumes"];
        if self.kind == Kind::Podman {
            // It would first ask them to stop, and wait.
            arguments.extend(["--time", "0"]);
        }
        arguments.extend(names);
        self.soon(arguments).map(drop)
    }

    /// What every container of a job is made with.
    fn create(&self, task: &str, name: &str, limits: &Limits) -> Result<Vec<OsString>, Error> {
        let mut arguments: Vec<String> = vec!["create".to_owned()];
        arguments.extend(self.labels(task)?);
        arguments.extend([
            format!("--name={name}"),
            format!("--network={}", self::name(task)),
            "--pull=never".to_owned(),
            "--cap-drop=ALL".to_owned(),
            "--security-opt=no-new-privileges".to_owned(),
            format!("--pids-limit={}", limits.processes),
            format!("--memory={}b", limits.memory_bytes),
            // Together with memory, so there's no swap on top.
            format!("--memory-swap={}b", limits.memory_bytes),
            format!(
                "--cpus={}.{:03}",
                limits.cpu_millis / 1000,
                limits.cpu_millis % 1000
            ),
        ]);
        if limits.may_change_users {
            let needed = ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"];
            arguments.extend(needed.map(|name| format!("--cap-add={name}")));
        }
        if limits.may_build_images {
            let needed = ["SETFCAP", "SYS_CHROOT"];
            arguments.extend(needed.map(|name| format!("--cap-add={name}")));
        }
        if self.kind == Kind::Podman {
            // It would pass on the machine's proxy with its password, and
            // mount more into images that contain systemd.
            arguments.extend(["--http-proxy=false", "--systemd=false"].map(str::to_owned));
            // A web server needs port 80. In the job's own network that takes
            // nobody else's, and Docker allows it by itself.
            arguments.push("--sysctl=net.ipv4.ip_unprivileged_port_start=0".to_owned());
        }
        // Asked each time, since it can move.
        if let Some(server) = self.server.as_ref().filter(|name| is_here(name)) {
            arguments.push(format!("--add-host={server}:host-gateway"));
        }
        Ok(arguments.into_iter().map(OsString::from).collect())
    }

    fn log_driver(&self) -> &'static str {
        match self.kind {
            Kind::Podman => "k8s-file",
            Kind::Docker => "local",
        }
    }

    fn labels(&self, task: &str) -> Result<[String; 2], Error> {
        let task = checked(task)?;
        Ok([
            format!("--label={RUNNER}={}", self.runner),
            format!("--label={TASK}={task}"),
        ])
    }

    fn command(&self, arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Command {
        let mut command = Command::new(&self.program);
        // In a group of its own, so that Ctrl+C reaches only the runner,
        // which then ends its jobs in order.
        command
            .args(arguments)
            .stdin(Stdio::null())
            .process_group(0);
        command
    }

    fn spawn(&self, mut command: Command) -> Result<Child, Error> {
        let program = self.program.display().to_string();
        command.spawn().map_err(|e| Error::Program(program, e))
    }

    fn soon(
        &self,
        arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Result<String, Error> {
        self.call(arguments, &[], soon(&AtomicBool::new(false)))
    }

    /// Runs the engine once and returns what it prints. An error has the
    /// last line of what it says.
    fn call(
        &self,
        arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
        input: &[u8],
        until: Until<'_>,
    ) -> Result<String, Error> {
        output(self.command(arguments), input, until)?.map_err(|errors| {
            let mut lines = errors.lines().rev().map(str::trim);
            let last = lines.find(|line| !line.is_empty());
            Error::Said(last.map_or_else(
                || format!("{} failed", self.program.display()),
                |line| line.chars().take(1000).collect(),
            ))
        })
    }
}

/// The name of a server in its address, if it has one that means the same
/// everywhere.
fn name_in(url: &str) -> Option<String> {
    let url: ureq::http::Uri = url.parse().ok()?;
    let host = url.host()?;
    let is_address = host.starts_with('[') || host.parse::<Ipv4Addr>().is_ok();
    (host != "localhost" && !is_address).then(|| host.to_owned())
}

/// Whether a name leads to this machine: it can only listen at its own
/// addresses.
fn is_here(name: &str) -> bool {
    let found = (name, 0).to_socket_addrs();
    found.is_ok_and(|mut found| found.any(|address| UdpSocket::bind(address).is_ok()))
}

/// Runs a program as Podman without root privileges sees the machine, with
/// its mounts and as all of its IDs. Returns what it prints if it works.
pub(crate) fn unshare(program: &[impl AsRef<OsStr>]) -> Option<String> {
    let mut podman = Command::new("podman");
    podman.arg("unshare").args(program);
    let said = output(podman, &[], soon(&AtomicBool::new(false)));
    said.ok()?.ok()
}

/// Runs a program and returns what it prints. The inner error is what it
/// says if it fails.
pub(crate) fn output(
    command: Command,
    input: &[u8],
    until: Until<'_>,
) -> Result<Result<String, String>, Error> {
    let (output, errors) = stream(command, input, until, |from| keep(from))?;
    Ok(errors.map_or_else(|| Ok(output.trim_end().to_owned()), Err))
}

/// Runs a program and gives `read` what it prints as it comes. Returns what
/// `read` does, and what the program says if it fails.
pub(crate) fn stream<T: Send>(
    mut command: Command,
    input: &[u8],
    until: Until<'_>,
    read: impl FnOnce(&mut dyn Read) -> T + Send,
) -> Result<(T, Option<String>), Error> {
    let program = command.get_program().display().to_string();
    let first = command.get_args().next().unwrap_or_default();
    let what = format!("{program} {}", first.display());
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| Error::Program(program, e))?;
    let to = child.stdin.take();
    let (output, errors) = (child.stdout.take(), child.stderr.take());
    let (is_open, is_closed) = sync_channel::<()>(0);
    thread::scope(|scope| {
        scope.spawn(move || {
            // If it doesn't read all, it has ended and says why.
            let _ = to.map(|mut to| to.write_all(input));
        });
        let output = scope.spawn(move || {
            // Closed when all is read, or when `read` has had enough.
            let _is_open = is_open;
            match output {
                Some(mut output) => read(&mut output),
                None => read(&mut io::empty()),
            }
        });
        let errors = scope.spawn(move || errors.map(keep).unwrap_or_default());
        let ended = wait(&mut child, &is_closed, until, &what);
        let output = output.join().unwrap_or_else(|e| resume_unwind(e));
        let errors = errors.join().unwrap_or_default();
        Ok((output, (!ended?).then_some(errors)))
    })
}

/// The label of an image with the files from `directory`.
fn made_for(directory: &Path) -> String {
    let files = crate::copies::hash(&directory.to_string_lossy());
    format!("org.slath.runner.files={files}")
}

/// A tar archive with the helper, in a directory where every user may make
/// more. Everything in it belongs to root. The runner's name is in it, so
/// that Podman keeps a layer for each: what happens to the containers of
/// one can't touch those of another.
fn archive(helper: &[u8], runner: &str) -> Vec<u8> {
    // As the name of the user, where there's room for 31 letters. The
    // number is what counts.
    let runner: String = runner.chars().filter(char::is_ascii_alphanumeric).collect();
    let runner = &runner[runner.len().saturating_sub(31)..];
    let mut all = Vec::with_capacity(helper.len() + 4 * BLOCK + END_OF_ARCHIVE);
    for (name, kind, mode, content) in [
        // Podman 5.6 and older ones take the mode from this name only, not from
        // `./`. Without it, jobs without rights can't make a folder there.
        ("/", '5', 0o1777, [].as_slice()),
        (HELPER, '0', 0o755, helper),
    ] {
        let size = content.len();
        // Name, mode, user, group, size, time, checksum, and kind. The
        // checksum counts as spaces while it's computed.
        let start = format!(
            "{name:\0<100}{mode:07o}\0{0:07o}\0{0:07o}\0{size:011o}\0{0:011o}\0",
            0
        );
        let end = format!("{kind}{:\0<100}ustar\000{runner}", "");
        let bytes = start.bytes().chain(end.bytes()).map(u32::from);
        let sum = bytes.sum::<u32>() + 8 * u32::from(b' ');
        let header = format!("{start}{sum:06o}\0 {end}");
        all.extend(format!("{header:\0<BLOCK$}").bytes());
        all.extend(content);
        all.resize(all.len().next_multiple_of(BLOCK), 0);
    }
    all.resize(all.len() + END_OF_ARCHIVE, 0);
    all
}

pub(crate) fn soon(cancelled: &AtomicBool) -> Until<'_> {
    Until {
        deadline: Instant::now() + SOON,
        cancelled,
    }
}

/// Waits for the end, and returns whether it went well.
fn wait(
    child: &mut Child,
    is_closed: &Receiver<()>,
    until: Until<'_>,
    what: &str,
) -> Result<bool, Error> {
    let why = loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if until.cancelled.load(Ordering::Relaxed) {
            break Error::Cancelled;
        }
        if Instant::now() >= until.deadline {
            break Error::TooLong(what.to_owned());
        }
        // A program ends right after its output, so there's no need to look
        // for that only now and then.
        if is_closed.recv_timeout(LOOK) == Err(RecvTimeoutError::Disconnected) {
            thread::sleep(Duration::from_millis(1));
        }
    };
    kill(child)?;
    Err(why)
}

/// Ends a program that has a group of its own, with what it has started. That
/// could keep its output open: without the variables of a session, Podman
/// goes on in a second process.
pub fn kill(child: &mut Child) -> io::Result<()> {
    let _ = rustix::process::kill_process_group(Pid::from_child(child), Signal::KILL);
    child.kill()?;
    child.wait().map(drop)
}

pub(crate) fn pause(time: Duration, until: Until<'_>) -> Result<(), Error> {
    let end = Instant::now() + time;
    loop {
        if until.cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        if now >= until.deadline {
            return Err(Error::TooLong("it".to_owned()));
        }
        thread::sleep(LOOK.min(end - now));
    }
}

/// Reads to the end, but keeps only the first part.
fn keep(mut from: impl Read) -> String {
    let mut kept = Vec::new();
    let _ = from.by_ref().take(MOST_OUTPUT).read_to_end(&mut kept);
    let _ = io::copy(&mut from, &mut io::sink());
    String::from_utf8_lossy(&kept).into_owned()
}

fn whole(image: &str) -> Result<String, Error> {
    full_name(image).ok_or_else(|| Error::Image(image.to_owned()))
}

fn name(task: &str) -> String {
    format!("slath-{task}")
}

fn service_name(task: &str, service: &Service) -> Result<String, Error> {
    let task = checked(task)?;
    Ok(format!("{}-{}", name(task), checked(&service.name)?))
}

/// IDs and names that go into arguments.
fn checked(name: &str) -> Result<&str, Error> {
    let is_inner = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    let is_name =
        (1..=100).contains(&name.len()) && !name.starts_with('-') && name.bytes().all(is_inner);
    is_name
        .then_some(name)
        .ok_or_else(|| Error::Refused(format!("the name `{}`", name.escape_debug())))
}

/// Variables in the form that both engines read. A name alone would take
/// the value from the engine's own environment.
fn env_file(env: &Pairs) -> Result<String, Error> {
    let mut text = String::new();
    for (name, value) in env {
        let is_inner = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        if name.is_empty()
            || name.starts_with(|c: char| c.is_ascii_digit())
            || !name.bytes().all(is_inner)
        {
            let why = format!("the variable `{}` of a service", name.escape_debug());
            return Err(Error::Refused(why));
        }
        if value.contains(['\n', '\r', '\0']) {
            let why = format!("a service’s variable can’t have several lines: `{name}`");
            return Err(Error::Said(why));
        }
        text.extend([name, "=", value, "\n"]);
    }
    Ok(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        memory_bytes: 1 << 30,
        cpu_millis: 1050,
        processes: 100,
        disk_bytes: 1 << 30,
        may_change_users: false,
        may_build_images: false,
    };

    fn pairs(of: &[(&str, &str)]) -> Pairs {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        of.iter().map(own).collect()
    }

    /// An engine that only says what it was called with.
    fn echo(kind: Kind) -> Engine {
        Engine::new(kind, PathBuf::from("/bin/echo"), "r1").unwrap()
    }

    /// An engine with a container that the `last`th try removes, and how
    /// often it was tried.
    fn removes_after(last: u32) -> (Result<(), Error>, usize) {
        let dir = tempfile::tempdir().unwrap();
        let (program, tries) = (dir.path().join("podman"), dir.path().join("tries"));
        let script = format!(
            "#!/bin/sh\n\
             tries='{}'\n\
             is_gone() {{ [ \"$(wc -l < \"$tries\")\" -ge {last} ]; }}\n\
             case \"$1\" in\n\
             ps) is_gone || echo c1 ;;\n\
             rm) echo \"$@\" >> \"$tries\"\n\
                 is_gone || {{ echo 'Error: it did not die' >&2; exit 1; }} ;;\n\
             esac\n",
            tries.display()
        );
        std::fs::write(&tries, "").unwrap();
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = Engine::new(Kind::Podman, program, "r1").unwrap();
        let removed = engine.remove("t1");
        let tried = std::fs::read_to_string(tries).unwrap();
        assert!(tried.lines().all(|l| l.ends_with(" c1")), "{tried}");
        (removed, tried.lines().count())
    }

    #[test]
    fn a_container_that_ends_late_is_removed_all_the_same() {
        let (removed, tried) = removes_after(3);
        removed.unwrap();
        assert_eq!(tried, 3);
    }

    #[test]
    fn a_container_that_never_ends_is_an_error() {
        let (removed, tried) = removes_after(100);
        assert_eq!(removed.unwrap_err().to_string(), "Error: it did not die");
        assert_eq!(tried, 6);
    }

    #[test]
    fn jobs_reach_a_server_on_the_same_machine() {
        assert_eq!(
            name_in("https://git.example.org:8443/x").unwrap(),
            "git.example.org"
        );
        for none in [
            "http://localhost:3000",
            "https://127.0.0.1",
            "https://[::1]:3000",
        ] {
            assert_eq!(name_in(none), None, "{none}");
        }
        assert!(is_here("127.0.0.1"));
        // One that no machine has.
        assert!(!is_here("192.0.2.1"));

        let layout = |is_rootless| Layout {
            root: PathBuf::from("/"),
            is_rootless,
            shares_images: true,
        };
        let known = |kind, version, is_rootless| {
            let engine = echo(kind).with_server("https://a.example", version, &layout(is_rootless));
            engine.of("other").unwrap().server.is_some()
        };
        assert!(known(Kind::Podman, "5.3.0", true));
        assert!(known(Kind::Podman, "6.2.0-dev", true));
        assert!(!known(Kind::Podman, "5.2.5", true));
        assert!(!known(Kind::Podman, "6.2.0", false));
        assert!(!known(Kind::Docker, "29.1.0", true));

        let options = |server: &str| {
            let mut engine = echo(Kind::Podman);
            engine.server = Some(server.to_owned());
            engine.create("t1", "slath-t1", &LIMITS).unwrap()
        };
        let mapped = OsString::from("--add-host=127.0.0.1:host-gateway");
        assert!(options("127.0.0.1").contains(&mapped));
        let elsewhere = options("192.0.2.1");
        assert!(
            !elsewhere
                .iter()
                .any(|a| a.to_string_lossy().contains("add-host"))
        );
    }

    #[test]
    fn conf_ci_04_containers_have_no_rights_unless_the_machine_allows_it() {
        let arguments = |limits: &Limits| {
            let made = echo(Kind::Podman).create("t1", "slath-t1", limits).unwrap();
            let made = made.into_iter().map(|a| a.into_string().unwrap());
            made.collect::<Vec<_>>()
        };
        let strict = arguments(&LIMITS);
        for argument in [
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--network=slath-t1",
            "--pids-limit=100",
            "--memory=1073741824b",
            "--memory-swap=1073741824b",
            "--cpus=1.050",
            "--http-proxy=false",
            "--sysctl=net.ipv4.ip_unprivileged_port_start=0",
        ] {
            assert!(
                strict.iter().any(|a| a == argument),
                "{argument}: {strict:?}"
            );
        }
        let forbidden = [
            "--cap-add",
            "--privileged",
            "--volume",
            "--mount",
            "--device",
        ];
        let has = |all: &[String], start: &str| all.iter().any(|a| a.starts_with(start));
        assert!(!forbidden.iter().any(|start| has(&strict, start)));
        let loose = arguments(&Limits {
            may_change_users: true,
            ..LIMITS
        });
        assert!(has(&loose, "--cap-add=SETUID") && !has(&loose, "--privileged"));
        assert!(!has(&loose, "--cap-add=SETFCAP") && !has(&loose, "--cap-add=SYS_CHROOT"));
        let builds = arguments(&Limits {
            may_build_images: true,
            ..LIMITS
        });
        assert!(has(&builds, "--cap-add=SETFCAP") && has(&builds, "--cap-add=SYS_CHROOT"));
        for refused in [
            "--privileged",
            "--device",
            "--volume",
            "--security-opt=seccomp",
        ] {
            assert!(!has(&builds, refused), "{refused}: {builds:?}");
        }
    }

    #[test]
    fn conf_ci_04_only_rootless_podman_lets_jobs_build_images() {
        let builds = Limits {
            may_build_images: true,
            ..LIMITS
        };
        for (kind, is_rootless, is_fine) in [
            (Kind::Podman, true, true),
            (Kind::Podman, false, false),
            (Kind::Docker, true, false),
            (Kind::Docker, false, false),
        ] {
            let layout = Layout {
                root: PathBuf::from("/"),
                is_rootless,
                shares_images: false,
            };
            let engine = echo(kind);
            assert_eq!(engine.can_give(&layout, &builds).is_ok(), is_fine);
            assert!(engine.can_give(&layout, &LIMITS).is_ok());
        }
    }

    #[test]
    fn conf_ci_04_nothing_from_the_server_becomes_an_option() {
        for bad in ["", "-a", "a b", "a\n", "a/b", "a=b", "ä", &"a".repeat(101)] {
            let program = PathBuf::from("/bin/echo");
            assert!(Engine::new(Kind::Docker, program, bad).is_err(), "{bad}");
            assert!(echo(Kind::Docker).create_network(bad).is_err(), "{bad}");
            assert!(echo(Kind::Docker).remove(bad).is_err(), "{bad}");
        }
        let cancelled = AtomicBool::new(false);
        for bad in ["--all", "dir:/etc", "oci:5000/a", "a b"] {
            let error = echo(Kind::Podman).pull(bad, soon(&cancelled)).unwrap_err();
            assert!(matches!(error, Error::Image(_)), "{bad}: {error}");
        }
    }

    // It reads the archive with options that only GNU's tar has.
    #[test]
    #[cfg_attr(not(target_os = "linux"), ignore = "jobs run without containers")]
    fn the_helper_becomes_an_archive() {
        for size in [0, 1, 512, 513] {
            let archive = archive(&vec![b'x'; size], "test-1");
            assert_eq!(archive.len() % BLOCK, 0);
            let mut tar = Command::new("tar");
            tar.args(["--numeric-owner", "--utc", "-tvf", "-"]);
            let now = AtomicBool::new(false);
            let list = output(tar, &archive, soon(&now)).unwrap().unwrap();
            let lines = list.lines().map(|line| {
                let mut words = line.split_whitespace();
                let [rights, owner, size] = [(); 3].map(|()| words.next().unwrap());
                format!("{rights} {owner} {size} {}", words.next_back().unwrap())
            });
            let expected = [
                "drwxrwxrwt 0/0 0 /".to_owned(),
                format!("-rwxr-xr-x 0/0 {size} slath-runner"),
            ];
            assert_eq!(lines.collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn conf_ci_04_variables_of_a_service_are_only_that() {
        let good = pairs(&[("A", "x y"), ("LD_PRELOAD", "#'\"$A=b"), ("_1", "")]);
        assert_eq!(
            env_file(&good).unwrap(),
            "A=x y\nLD_PRELOAD=#'\"$A=b\n_1=\n"
        );
        for (name, value) in [
            ("", "a"),
            ("1", "a"),
            ("A=B", "a"),
            ("#A", "a"),
            ("A", "a\nB=b"),
        ] {
            assert!(
                env_file(&pairs(&[(name, value)])).is_err(),
                "{name}={value}"
            );
        }
    }

    #[test]
    fn a_call_ends_when_it_should() {
        let sh = Engine::new(Kind::Podman, PathBuf::from("/bin/sh"), "r1").unwrap();
        let cancelled = AtomicBool::new(false);
        let until = |ms| Until {
            deadline: Instant::now() + Duration::from_millis(ms),
            cancelled: &cancelled,
        };
        let said = sh.call(["-c", "cat; echo no >&2"], b"yes", until(5000));
        assert_eq!(said.unwrap(), "yes");
        let error = sh.call(
            ["-c", "echo a >&2; echo ' b ' >&2; exit 1"],
            &[],
            until(5000),
        );
        assert_eq!(error.unwrap_err().to_string(), "b");
        let start = Instant::now();
        let error = sh.call(["-c", "sleep 60 & wait"], &[], until(100));
        assert!(matches!(error, Err(Error::TooLong(_))));
        cancelled.store(true, Ordering::Relaxed);
        let error = sh.call(["-c", "exec sleep 60"], &[], until(60_000));
        assert!(matches!(error, Err(Error::Cancelled)));
        assert!(start.elapsed() < Duration::from_secs(10));
        // A lot of output doesn't block it.
        let much = sh.soon(["-c", "head -c 3000000 /dev/zero | tr '\\0' x; echo e >&2"]);
        assert_eq!(much.unwrap().len(), 1024 * 1024);
    }

    /// As Podman does it without the variables of a session.
    #[test]
    fn a_client_of_two_processes_ends_with_both() {
        let sh = Engine::new(Kind::Podman, PathBuf::from("/bin/sh"), "r1").unwrap();
        let mut client = sh.command(["-c", "sleep 60 & echo >&2; wait"]);
        client.stderr(Stdio::piped());
        let mut client = sh.spawn(client).unwrap();
        let mut errors = client.stderr.take().unwrap();
        // Both are there.
        errors.read_exact(&mut [0]).unwrap();
        let start = Instant::now();
        kill(&mut client).unwrap();
        assert_eq!(keep(errors), "");
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}
