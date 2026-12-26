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
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use slath_runner_protocol::{Container, Health, Service};
use slath_workflow::image::full_name;

use crate::state::Pairs;

/// Where a container has the helper, the workspace, and the home directory.
pub const INSIDE: &str = "/slath";

/// Which runner a container or network belongs to.
const RUNNER: &str = "org.slath.runner";
/// Which of its tasks.
const TASK: &str = "org.slath.task";

/// How much of what the engine prints is kept.
const MOST_OUTPUT: u64 = 1024 * 1024;

const LOOK: Duration = Duration::from_millis(10);

/// For calls that only take long if something is wrong.
const SOON: Duration = Duration::from_secs(60);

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
    /// Lets root in the container change owners and become other users
    /// there. Package managers do that, and most images of databases when
    /// they start. Without it, a container has no capabilities at all.
    pub may_change_users: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} can't be started: {1}")]
    Program(String, io::Error),
    /// In the engine's own words.
    #[error("{0}")]
    Said(String),
    #[error("{0} took too long")]
    TooLong(String),
    #[error("cancelled")]
    Cancelled,
    #[error("`{0}` isn't the name of an image")]
    Image(String),
    /// The server checks these, so one of both sides is wrong.
    #[error("the server sent something that can't be: {0}")]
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

#[derive(Debug, Clone)]
pub struct Engine {
    pub kind: Kind,
    program: PathBuf,
    /// Stands at everything that this runner makes, so that it finds its
    /// own things again and nothing else.
    runner: String,
}

impl Engine {
    /// `runner` is the ID that the server gave this runner.
    pub fn new(kind: Kind, program: PathBuf, runner: &str) -> Result<Self, Error> {
        Ok(Self {
            kind,
            program,
            runner: checked(runner)?.to_owned(),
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

    /// Whether containers run without root's rights on this machine.
    pub fn is_rootless(&self) -> Result<bool, Error> {
        Ok(match self.kind {
            Kind::Podman => {
                self.soon(["info", "--format", "{{.Host.Security.Rootless}}"])? == "true"
            }
            Kind::Docker => {
                let options = self.soon(["info", "--format", "{{json .SecurityOptions}}"])?;
                options.contains("name=rootless")
            }
        })
    }

    /// Where the engine keeps images and containers.
    pub fn storage(&self) -> Result<PathBuf, Error> {
        let format = match self.kind {
            Kind::Podman => "{{.Store.GraphRoot}}",
            Kind::Docker => "{{.DockerRootDir}}",
        };
        self.soon(["info", "--format", format]).map(PathBuf::from)
    }

    /// Makes an image with nothing in it, without asking any registry.
    pub(crate) fn make_empty_image(&self, image: &str) -> Result<(), Error> {
        // What an archive without files looks like.
        let archive = [0; 1024];
        let cancelled = AtomicBool::new(false);
        self.call(["import", "-", &whole(image)?], &archive, soon(&cancelled))?;
        Ok(())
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
        if self
            .soon(["image", "inspect", "--format", "{{.Id}}", &image])
            .is_ok()
        {
            return Ok(false);
        }
        self.call(["pull", "--quiet", &image], &[], until)?;
        Ok(true)
    }

    /// Makes the container for the steps of a job. `files` comes from
    /// [`stage`]. The job's own variables aren't in it: the helper gets
    /// them for each step.
    pub fn create_job(
        &self,
        task: &str,
        container: &Container,
        limits: &Limits,
        files: &Path,
    ) -> Result<String, Error> {
        let name = name(task);
        let image = whole(&container.image)?;
        let mut arguments = self.create(task, &name, limits)?;
        // The engine keeps no log of what the helper says.
        arguments.extend(["--interactive", "--log-driver", "none"].map(OsString::from));
        let helper = format!("{INSIDE}/slath-runner");
        arguments.extend(["--entrypoint", &helper, "--", &image, "inside"].map(OsString::from));
        self.soon(arguments)?;
        let to = format!("{name}:/");
        self.soon([OsStr::new("cp"), files.as_os_str(), OsStr::new(&to)])?;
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
        let mut arguments = self.create(task, &name, limits)?;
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
                let why = format!("the service `{}` has ended", service.name);
                return Err(Error::Said(why));
            }
            if Instant::now() >= give_up {
                let why = format!("the service `{}` isn't ready: {error}", service.name);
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

    /// Removes everything of one task.
    pub fn remove(&self, task: &str) -> Result<(), Error> {
        let [_, of_task] = self.labels(task)?;
        self.remove_all(&of_task)
    }

    /// Removes everything of this runner's tasks, for the time before the
    /// first one. After a crash, something can be left.
    pub fn remove_leftovers(&self) -> Result<(), Error> {
        self.remove_all(&format!("--label={RUNNER}={}", self.runner))
    }

    fn remove_all(&self, label: &str) -> Result<(), Error> {
        let filter = label.replacen("--label=", "--filter=label=", 1);
        // Both labels have to fit, whichever is asked for.
        let own = format!("--filter=label={RUNNER}={}", self.runner);
        let containers = self.soon(["ps", "--all", "--quiet", &own, &filter])?;
        let mut arguments = vec!["rm", "--force", "--volumes"];
        if self.kind == Kind::Podman {
            // It would first ask them to stop, and wait.
            arguments.extend(["--time", "0"]);
        }
        let count = arguments.len();
        arguments.extend(containers.lines());
        if arguments.len() > count {
            self.soon(arguments)?;
        }
        let networks = self.soon(["network", "ls", "--quiet", &own, &filter])?;
        let mut arguments = vec!["network", "rm"];
        arguments.extend(networks.lines());
        if arguments.len() > 2 {
            self.soon(arguments)?;
        }
        Ok(())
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
        if self.kind == Kind::Podman {
            // It would pass on the machine's proxy with its password, and
            // mount more into images that contain systemd.
            arguments.extend(["--http-proxy=false", "--systemd=false"].map(str::to_owned));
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

/// Runs a program and returns what it prints. The inner error is what it
/// says if it fails.
pub(crate) fn output(
    mut command: Command,
    input: &[u8],
    until: Until<'_>,
) -> Result<Result<String, String>, Error> {
    let program = command.get_program().display().to_string();
    let first = command.get_args().next().unwrap_or_default();
    let what = format!("{program} {}", first.display());
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| Error::Program(program, e))?;
    let to = child.stdin.take();
    let (output, errors) = (child.stdout.take(), child.stderr.take());
    thread::scope(|scope| {
        scope.spawn(move || {
            // If it doesn't read all, it has ended and says why.
            let _ = to.map(|mut to| to.write_all(input));
        });
        let output = scope.spawn(move || output.map(keep).unwrap_or_default());
        let errors = scope.spawn(move || errors.map(keep).unwrap_or_default());
        let ended = wait(&mut child, until, &what);
        let output = output.join().unwrap_or_default();
        let errors = errors.join().unwrap_or_default();
        Ok(if ended? {
            Ok(output.trim_end().to_owned())
        } else {
            Err(errors)
        })
    })
}

/// Makes the directory that goes into each job's container, once per start
/// of the runner. Returns what [`Engine::create_job`] needs.
pub fn stage(in_directory: &Path, helper: &Path) -> io::Result<PathBuf> {
    let directory = in_directory.join(INSIDE.trim_start_matches('/'));
    let mode = std::fs::Permissions::from_mode;
    std::fs::create_dir_all(&directory)?;
    // An image may have a user of its own, whose helper makes directories
    // there but can't replace the program. Docker would leave directories
    // made here to a user of this machine, and Git refuses to work in one
    // that belongs to somebody else.
    std::fs::set_permissions(&directory, mode(0o1777))?;
    // Another name first, since a copy that runs can't be written to.
    let (new, to) = (directory.join("new"), directory.join("slath-runner"));
    std::fs::copy(helper, &new)?;
    std::fs::set_permissions(&new, mode(0o755))?;
    std::fs::rename(new, to)?;
    Ok(directory)
}

fn soon(cancelled: &AtomicBool) -> Until<'_> {
    Until {
        deadline: Instant::now() + SOON,
        cancelled,
    }
}

/// Waits for the end, and returns whether it went well.
fn wait(child: &mut Child, until: Until<'_>, what: &str) -> Result<bool, Error> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if let Err(e) = pause(LOOK, until) {
            // With what it has started, which could keep its output open.
            let _ = rustix::process::kill_process_group(Pid::from_child(child), Signal::KILL);
            child.kill()?;
            child.wait()?;
            return Err(match e {
                Error::TooLong(_) => Error::TooLong(what.to_owned()),
                other => other,
            });
        }
    }
}

fn pause(time: Duration, until: Until<'_>) -> Result<(), Error> {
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
            let why = format!("a service's variable can't have several lines: `{name}`");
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
        may_change_users: false,
    };

    fn pairs(of: &[(&str, &str)]) -> Pairs {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        of.iter().map(own).collect()
    }

    /// An engine that only says what it was called with.
    fn echo(kind: Kind) -> Engine {
        Engine::new(kind, PathBuf::from("/bin/echo"), "r1").unwrap()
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
}
