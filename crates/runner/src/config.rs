// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What the machine's owner decides, and what registration has left.
//!
//! The server never changes the configuration: whoever takes it over must
//! not be able to weaken what keeps jobs from this machine.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use slath_runner_protocol::{Mode, Secret};

use crate::engine::{Kind, Limits};

const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// How many jobs run at once.
    #[serde(default = "one")]
    pub jobs: u32,
    /// Where the runner keeps its credential and works:
    /// `/var/lib/slath-runner` if that's there or this is root, or else
    /// `~/.local/state/slath-runner`.
    #[serde(default = "state_dir")]
    pub state_dir: PathBuf,
    /// Certificates in PEM to trust instead of the usual ones.
    pub ca_file: Option<PathBuf>,
    #[serde(default)]
    pub container: ContainerConfig,
}

/// How jobs run in containers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContainerConfig {
    /// `podman` or `docker`; the first that's there if it's missing.
    pub engine: Option<EngineName>,
    /// For jobs that name none.
    pub image: Option<String>,
    /// For each container; a share of the machine's if it's missing.
    pub memory_mib: Option<u64>,
    /// For each container; all if it's missing.
    pub cpus: Option<f64>,
    pub processes: Option<u32>,
    /// For all containers of a job together.
    pub disk_mib: Option<u64>,
    /// Lets package managers and databases change users in a container.
    pub may_change_users: bool,
    /// Lets jobs build images, which includes changing users. Only with
    /// rootless Podman.
    pub may_build_images: bool,
}

impl Default for ContainerConfig {
    fn default() -> Self {
        Self {
            engine: None,
            image: None,
            memory_mib: None,
            cpus: None,
            processes: None,
            disk_mib: None,
            // Most jobs that start from a plain image install something.
            may_change_users: true,
            may_build_images: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineName {
    Podman,
    Docker,
}

/// What the server gave this runner when it registered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub server: String,
    pub runner: String,
    pub name: String,
    pub credential: Secret,
    /// The server has fixed it, too.
    pub mode: Mode,
    pub ephemeral: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("{}: {why}", .path.display())]
pub struct Error {
    path: PathBuf,
    why: String,
}

impl Error {
    fn new(path: &Path, why: impl ToString) -> Self {
        Self {
            path: path.to_owned(),
            why: why.to_string(),
        }
    }
}

fn one() -> u32 {
    1
}

fn state_dir() -> PathBuf {
    usual("/var/lib/slath-runner", "XDG_STATE_HOME", ".local/state")
}

/// Where the configuration is if nobody says it.
pub fn usual_path() -> PathBuf {
    usual("/etc/slath-runner", "XDG_CONFIG_HOME", ".config").join("config.toml")
}

/// The directory of the whole machine if it's there. Otherwise a user has
/// one of their own, so that a runner needs nobody's preparation.
fn usual(of_machine: &str, variable: &str, below_home: &str) -> PathBuf {
    let is_root = rustix::process::getuid().is_root();
    let named = std::env::var_os(variable).map(PathBuf::from);
    let home = std::env::home_dir().map(|home| home.join(below_home));
    choose(Path::new(of_machine), is_root, [named, home])
}

fn choose(of_machine: &Path, is_root: bool, of_user: [Option<PathBuf>; 2]) -> PathBuf {
    if is_root || of_machine.exists() {
        return of_machine.to_owned();
    }
    let mut of_user = of_user.into_iter().flatten();
    let directory = of_user.find(|path| path.is_absolute());
    directory.map_or_else(
        || of_machine.to_owned(),
        |directory| directory.join("slath-runner"),
    )
}

impl Config {
    /// Reads the file. Without one, everything is as usual.
    pub fn read(path: &Path) -> Result<Self, Error> {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            text => text.map_err(|e| Error::new(path, e))?,
        };
        let config: Self = toml::from_str(&text).map_err(|e| Error::new(path, e))?;
        config.check().map_err(|why| Error::new(path, why))?;
        Ok(config)
    }

    fn check(&self) -> Result<(), &'static str> {
        let cpus = self.container.cpus;
        if !(1..=1000).contains(&self.jobs) {
            Err("`jobs` must be from 1 to 1000")
        } else if cpus.is_some_and(|cpus| !(0.01..=10_000.0).contains(&cpus)) {
            Err("`container.cpus` must be from 0.01 to 10000")
        } else if self.container.memory_mib.is_some_and(|mib| mib < 64) {
            Err("`container.memory_mib` must be at least 64")
        } else if self.container.processes.is_some_and(|count| count < 16) {
            Err("`container.processes` must be at least 16")
        } else if self.container.disk_mib.is_some_and(|mib| mib < 64) {
            Err("`container.disk_mib` must be at least 64")
        } else {
            Ok(())
        }
    }

    /// The limits of one container.
    pub fn limits(&self) -> Limits {
        let container = &self.container;
        let memory_bytes = container.memory_mib.map_or_else(
            // Some is left for the machine itself.
            || (machine_memory() / 10 * 9 / u64::from(self.jobs)).max(64 * MIB),
            |mib| mib.saturating_mul(MIB),
        );
        let all = std::thread::available_parallelism().map_or(1, usize::from);
        let cpus = container.cpus.unwrap_or(all as f64);
        Limits {
            memory_bytes,
            // Checked when it was read.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            cpu_millis: (cpus * 1000.0) as u64,
            processes: container.processes.unwrap_or(4096),
            disk_bytes: container.disk_mib.unwrap_or(20 * 1024).saturating_mul(MIB),
            may_change_users: container.may_change_users || container.may_build_images,
            may_build_images: container.may_build_images,
        }
    }
}

impl From<EngineName> for Kind {
    fn from(name: EngineName) -> Self {
        match name {
            EngineName::Podman => Self::Podman,
            EngineName::Docker => Self::Docker,
        }
    }
}

/// Whether jobs can run in containers here. The runner puts itself into
/// them, and they are Linux on every machine.
pub const HAS_CONTAINERS: bool = cfg!(target_os = "linux");

/// The machine's memory in bytes, where jobs can run in containers.
pub fn machine_memory() -> u64 {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let line = info.lines().find_map(|line| line.strip_prefix("MemTotal:"));
    let kib = line.and_then(|line| line.trim().strip_suffix(" kB")?.parse::<u64>().ok());
    kib.map_or(1024 * MIB, |kib| kib * 1024)
}

impl Identity {
    fn path(state_dir: &Path) -> PathBuf {
        state_dir.join("runner.json")
    }

    /// Nothing if it hasn't been registered yet.
    pub fn read(state_dir: &Path) -> Result<Option<Self>, Error> {
        let path = Self::path(state_dir);
        let text = match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text.map_err(|e| Error::new(&path, e))?,
        };
        let identity = serde_json::from_str(&text);
        // The error could quote the credential.
        identity
            .map(Some)
            .map_err(|_| Error::new(&path, "it isn't valid; register again"))
    }

    /// Keeps it where only this user can read it. There must be none.
    pub fn write(&self, state_dir: &Path) -> Result<(), Error> {
        let path = Self::path(state_dir);
        let write = || {
            let mut file = Self::create(state_dir)?;
            serde_json::to_writer(&mut file, self)?;
            file.write_all(b"\n")?;
            file.sync_all()
        };
        write().map_err(|e: io::Error| Error::new(&path, e))
    }

    /// Fails if there's one, before a token is used up.
    pub fn check_free(state_dir: &Path) -> Result<(), Error> {
        let path = Self::path(state_dir);
        if path.exists() {
            let why = "this machine is registered already; remove the file to do it again";
            return Err(Error::new(&path, why));
        }
        let can_write = Self::create(state_dir).and_then(|_| std::fs::remove_file(&path));
        can_write.map_err(|e| Error::new(&path, e))
    }

    fn create(state_dir: &Path) -> io::Result<File> {
        let mut directory = std::fs::DirBuilder::new();
        directory.recursive(true).mode(0o700).create(state_dir)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        options.open(Self::path(state_dir))
    }

    /// The file or directory that others on this machine can get at, if
    /// there's one.
    pub fn exposed(state_dir: &Path) -> Option<PathBuf> {
        [state_dir.to_owned(), Self::path(state_dir)]
            .into_iter()
            .find(|path| {
                let known = path.metadata();
                known.is_ok_and(|known| known.permissions().mode() & 0o077 != 0)
            })
    }

    pub fn remove(state_dir: &Path) -> Result<(), Error> {
        let path = Self::path(state_dir);
        std::fs::remove_file(&path).map_err(|e| Error::new(&path, e))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn read(text: &str) -> Result<Config, Error> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), text).unwrap();
        Config::read(file.path())
    }

    #[test]
    fn a_runner_works_without_a_configuration() {
        let config = Config::read(Path::new("/no/such/file")).unwrap();
        assert_eq!(config, read("").unwrap());
        assert_eq!(config.jobs, 1);
        assert!(config.limits().may_change_users && !config.limits().may_build_images);
        assert!(config.limits().memory_bytes > 64 * MIB);
    }

    #[test]
    fn a_user_needs_no_directory_of_the_machine() {
        let there = tempfile::tempdir().unwrap();
        let missing = there.path().join("no");
        let path = |path: &str| Some(PathBuf::from(path));
        let both = [path("/x"), path("/home/a/.config")];
        assert_eq!(choose(there.path(), false, both.clone()), there.path());
        assert_eq!(choose(&missing, true, both.clone()), missing);
        assert_eq!(choose(&missing, false, both), Path::new("/x/slath-runner"));
        let relative = [path("x"), path("/home/a/.config")];
        let home = Path::new("/home/a/.config/slath-runner");
        assert_eq!(choose(&missing, false, relative), home);
        assert_eq!(choose(&missing, false, [None, None]), missing);
    }

    #[test]
    fn conf_ci_04_the_owner_sets_the_limits() {
        let text = "jobs = 4\n[container]\nengine = \"docker\"\nmemory_mib = 512\n\
            cpus = 1.5\nprocesses = 99\ndisk_mib = 100\nmay_change_users = false\n";
        let config = read(text).unwrap();
        assert_eq!(config.container.engine, Some(EngineName::Docker));
        let limits = Limits {
            memory_bytes: 512 * MIB,
            cpu_millis: 1500,
            processes: 99,
            disk_bytes: 100 * MIB,
            may_change_users: false,
            may_build_images: false,
        };
        assert_eq!(config.limits(), limits);
        let builds = "[container]\nmay_change_users = false\nmay_build_images = true";
        let builds = read(builds).unwrap();
        assert!(builds.limits().may_build_images && builds.limits().may_change_users);
        for bad in [
            "jobs = 0",
            "job = 1",
            "[container]\ndisk_mib = 1",
            "[container]\nprivileged = true",
            "[container]\ncpus = nan",
            "[container]\ncpus = -1.0",
            "[container]\nmemory_mib = 1",
            "[container]\nengine = \"lxc\"",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn conf_docs_01_every_setting_is_in_the_guide() {
        let guide = include_str!("../../../docs/ci/runner-configuration.md");
        for text in ["nothing = 1", "[container]\nnothing = 1"] {
            let error = read(text).unwrap_err().to_string();
            let (_, known) = error.split_once("expected one of ").unwrap();
            let names: Vec<&str> = known.split('`').skip(1).step_by(2).collect();
            assert!(names.len() >= 4, "{error}");
            for name in names {
                let forms = [format!("\n| `{name}` | "), format!("\n### `[{name}]`")];
                assert!(forms.iter().any(|form| guide.contains(form)), "{name}");
            }
        }
        for example in guide.split("```toml\n").skip(1) {
            let (example, _) = example.split_once("```").unwrap();
            // The last one is Podman's.
            if !example.starts_with("[network]") {
                read(example).unwrap();
            }
        }
    }

    #[test]
    fn conf_sec_06_only_the_runner_reads_its_credential() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        assert!(Identity::read(&state).unwrap().is_none());
        Identity::check_free(&state).unwrap();
        let identity = Identity {
            server: "https://a.org".to_owned(),
            runner: "r1".to_owned(),
            name: "a".to_owned(),
            credential: Secret::new("the credential"),
            mode: Mode::Host,
            ephemeral: false,
        };
        identity.write(&state).unwrap();
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&state), 0o700);
        assert_eq!(mode(&state.join("runner.json")), 0o600);
        let known = Identity::read(&state).unwrap().unwrap();
        assert_eq!(known.credential.expose(), "the credential");
        assert!(!format!("{known:?}").contains("the credential"));
        // Neither replaced nor shown in an error.
        assert!(Identity::check_free(&state).is_err() && identity.write(&state).is_err());
        std::fs::write(state.join("runner.json"), "{\"credential\": \"the cred").unwrap();
        let error = Identity::read(&state).unwrap_err().to_string();
        assert!(!error.contains("the cred"), "{error}");
        Identity::remove(&state).unwrap();
        assert!(Identity::read(&state).unwrap().is_none());
    }
}
