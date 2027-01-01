// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Git on the runner's machine, for the repositories that jobs need.
//!
//! It takes nothing from the machine's configuration, runs no hooks, and
//! talks only to the server that the runner is registered at.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use slath_runner_protocol::Secret;

use crate::engine::{self, Until, output};
use crate::place;

/// How this machine gets repositories.
#[derive(Debug, Clone)]
pub struct Git {
    /// The address that the runner is registered at. The job's token goes
    /// nowhere else, whatever the job says.
    pub server: String,
    /// For copies of repositories, and for what's on its way.
    pub directory: PathBuf,
    /// Certificates to trust instead of the usual ones.
    pub ca_file: Option<PathBuf>,
    /// Whether it keeps copies, so that the next job fetches only what's
    /// new.
    pub keeps_copies: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Said(String),
    #[error("{0}")]
    Program(#[from] engine::Error),
    #[error("{0}")]
    Place(#[from] place::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl Git {
    /// Removes what a runner that was killed has left.
    pub fn clean(&self) -> std::io::Result<()> {
        remove(&self.directory.join("on-its-way"))
    }

    /// Whether the repositories are on this machine, for a run without a
    /// server, and this one isn't there.
    pub(crate) fn is_without(&self, repository: &str) -> bool {
        self.server
            .strip_prefix("file://")
            .is_some_and(|directory| {
                let directory = PathBuf::from(directory.replace("%25", "%"));
                !directory.join(format!("{repository}.git")).is_dir()
            })
    }

    /// A new directory, gone with what's returned.
    pub(crate) fn on_its_way(&self) -> std::io::Result<tempfile::TempDir> {
        let all = self.directory.join("on-its-way");
        std::fs::create_dir_all(&all)?;
        tempfile::tempdir_in(all)
    }
}

/// What Git says about its version, which shows that it's there.
pub fn version() -> Result<String, String> {
    let output = Command::new("git").arg("--version").output();
    let output = output.map_err(|e| format!("Git can’t be started: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Git for one job.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Run<'a> {
    pub git: &'a Git,
    pub token: &'a Secret,
    pub until: Until<'a>,
}

impl Run<'_> {
    /// Runs Git without anything of this machine's configuration.
    pub fn git(&self, directory: &Path, arguments: &[&str]) -> Result<String, Error> {
        self.git_with(directory, arguments, &[])
    }

    pub fn git_with(
        &self,
        directory: &Path,
        arguments: &[&str],
        input: &[u8],
    ) -> Result<String, Error> {
        let command = self.command(directory, arguments);
        output(command, input, self.until)?.map_err(|errors| failed(&errors))
    }

    /// Runs Git, and gives `read` what it prints as it comes.
    pub fn stream<T: Send>(
        &self,
        directory: &Path,
        arguments: &[&str],
        input: &[u8],
        read: impl FnOnce(&mut dyn Read) -> Result<T, Error> + Send,
    ) -> Result<T, Error> {
        let command = self.command(directory, arguments);
        match engine::stream(command, input, self.until, read)? {
            // Git then fails since nobody reads on.
            (Err(Error::Place(e)), _) => Err(e.into()),
            (_, Some(errors)) => Err(failed(&errors)),
            (read, None) => read,
        }
    }

    fn command(&self, directory: &Path, arguments: &[&str]) -> Command {
        let mut settings = vec![
            ("core.hooksPath".to_owned(), "/dev/null".to_owned()),
            ("init.templateDir".to_owned(), String::new()),
            ("init.defaultBranch".to_owned(), "main".to_owned()),
            ("advice.detachedHead".to_owned(), "false".to_owned()),
            ("checkout.workers".to_owned(), "0".to_owned()),
            ("credential.helper".to_owned(), String::new()),
            ("gc.autoDetach".to_owned(), "false".to_owned()),
            ("maintenance.autoDetach".to_owned(), "false".to_owned()),
            ("http.followRedirects".to_owned(), "false".to_owned()),
            ("protocol.allow".to_owned(), "never".to_owned()),
            ("protocol.version".to_owned(), "2".to_owned()),
            // As from Git 3.0 on: what a repository holds could itself look
            // like one, with settings that start programs.
            ("safe.bareRepository".to_owned(), "explicit".to_owned()),
        ];
        // `file` for its own copies.
        for name in ["https", "http", "file"] {
            settings.push((format!("protocol.{name}.allow"), "always".to_owned()));
        }
        let server = format!("http.{}/", self.git.server);
        settings.push((format!("{server}.extraHeader"), header(self.token)));
        if let Some(path) = &self.git.ca_file {
            settings.push(("http.sslCAInfo".to_owned(), path.display().to_string()));
        }
        let mut command = Command::new("git");
        command.args(arguments).current_dir(directory).env_clear();
        for name in [
            "PATH",
            "http_proxy",
            "https_proxy",
            "HTTPS_PROXY",
            "no_proxy",
            "NO_PROXY",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", "/dev/null")
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            // Not in the command line, which everybody on the machine sees.
            .env("GIT_CONFIG_COUNT", settings.len().to_string());
        if directory.starts_with(self.git.directory.join("copies")) {
            command.env("GIT_DIR", ".");
        }
        for (n, (key, value)) in settings.iter().enumerate() {
            command.env(format!("GIT_CONFIG_KEY_{n}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{n}"), value);
        }
        command
    }

    /// Makes a repository that can have this commit.
    pub fn start(&self, tree: &Path, commit: &str) -> Result<(), Error> {
        let format = if commit.len() == 64 { "sha256" } else { "sha1" };
        let format = format!("--object-format={format}");
        self.git(tree, &["init", "--quiet", &format])?;
        Ok(())
    }

    pub fn fetch(
        &self,
        into: &Path,
        from: &str,
        depth: Option<u32>,
        refs: &[String],
    ) -> Result<(), Error> {
        let depth = depth.map(|depth| format!("--depth={depth}"));
        let mut arguments = vec!["fetch", "--quiet", "--no-tags", "--force"];
        if !into.starts_with(self.git.directory.join("copies")) {
            // It's gone in a moment. A copy is tidied up now and then.
            arguments.push("--no-auto-maintenance");
        }
        arguments.extend([
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--prune",
        ]);
        arguments.extend(depth.as_deref());
        arguments.extend(["--", from]);
        arguments.extend(refs.iter().map(String::as_str));
        self.git(into, &arguments)?;
        Ok(())
    }

    /// The commit behind a name, and the full name. A branch comes before a
    /// tag, as on GitHub.
    pub fn find(&self, url: &str, name: &str) -> Result<(String, String), Error> {
        let names = if name.starts_with("refs/") {
            vec![name.to_owned()]
        } else {
            vec![format!("refs/heads/{name}"), format!("refs/tags/{name}")]
        };
        let peeled: Vec<_> = names.iter().map(|name| format!("{name}^{{}}")).collect();
        let mut arguments = vec!["ls-remote", "--quiet", "--", url];
        arguments.extend(names.iter().chain(&peeled).map(String::as_str));
        let found = self.git(&self.git.directory, &arguments)?;
        let found: Vec<_> = found
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect();
        let commit = |name: &str| found.iter().find(|(_, known)| *known == name);
        for (name, peeled) in names.iter().zip(&peeled) {
            // Of a tag with a message, the commit it points to.
            if let Some((commit, _)) = commit(peeled).or_else(|| commit(name)) {
                return Ok(((*commit).to_owned(), name.clone()));
            }
        }
        Err(Error::Said(format!("There’s no branch or tag `{name}`.")))
    }

    /// The commit and the name of the default branch.
    pub fn head(&self, url: &str) -> Result<(String, String), Error> {
        let arguments = ["ls-remote", "--quiet", "--symref", "--", url, "HEAD"];
        let found = self.git(&self.git.directory, &arguments)?;
        let mut name = None;
        let mut commit = None;
        for line in found.lines() {
            let to = line.strip_suffix("\tHEAD").unwrap_or_default();
            match to.strip_prefix("ref: ") {
                Some(to) => name = Some(to.to_owned()),
                None if is_commit(to) => commit = Some(to.to_owned()),
                None => {}
            }
        }
        commit
            .zip(name)
            .ok_or_else(|| Error::Said("The repository is empty.".to_owned()))
    }
}

/// What's wrong, from all that Git says about it.
fn failed(errors: &str) -> Error {
    let lines = errors.lines().map(str::trim);
    let is_reason = |line: &&str| line.starts_with("fatal: ") || line.starts_with("error: ");
    let why = lines.clone().find(is_reason);
    let why = why.or_else(|| lines.clone().next_back());
    Error::Said(format!(
        "Git couldn’t do it: {}",
        why.unwrap_or("it says nothing")
    ))
}

/// The token as Git sends it.
pub(crate) fn header(token: &Secret) -> String {
    let basic = STANDARD.encode(format!("x-access-token:{}", token.expose()));
    format!("Authorization: Basic {basic}")
}

/// Removes a directory if it's there.
pub(crate) fn remove(directory: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(directory) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(crate) fn is_commit(name: &str) -> bool {
    matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether Git could have a ref with that name. This keeps out options and
/// everything that means something else in Git's arguments.
pub(crate) fn is_name(name: &str) -> bool {
    let is_bad = |c: char| c.is_control() || " ~^:?*[\\".contains(c);
    !name.is_empty()
        && !name.starts_with(['-', '/', '+'])
        && !name.ends_with(['/', '.'])
        && !name.contains(is_bad)
        && !["..", "//", "@{", "/."]
            .iter()
            .any(|bad| name.contains(bad))
}
