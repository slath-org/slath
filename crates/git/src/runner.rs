// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The hardened Git runner.
//!
//! This is the **only** place in the workspace that spawns Git. Every process:
//!
//! 1. runs the configured absolute binary;
//! 2. gets a scrubbed, fixed environment;
//! 3. gets `--git-dir=<abs path>` and cwd `<data_dir>/git-home`;
//! 4. gets `-c core.hooksPath=…`, `-c core.fsmonitor=false`, `-c protocol.allow=never`,
//!    and settings that sync every object and ref to disk;
//! 5. runs in its own process group that is killed on timeout, output overflow, or drop;
//! 6. holds a permit of the global concurrency semaphore while it runs;
//! 7. has its stderr captured (capped) for logs only.

use std::ffi::{OsStr, OsString};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::error::{GitError, LimitKind};
use crate::version::{GitVersion, MIN_GIT_VERSION};

/// Maximum stderr kept per process.
pub const STDERR_CAP: usize = 64 * 1024;

/// `PATH` given to every Git process.
const CHILD_PATH: &str = "/usr/bin:/bin";

/// Every object is on disk before the ref that needs it moves, and the ref
/// before Slath confirms it, so a push or merge survives a power cut. Git
/// by itself syncs only packs, not refs and not loose objects, which is how
/// small pushes and everything the server writes are stored. Passed to
/// every command, and on to those it starts, so it doesn't depend on a
/// repository's config. `durable` does what Git has no setting for.
const DURABLE: [&str; 4] = [
    "-c",
    "core.fsync=loose-object,reference",
    "-c",
    "core.fsyncMethod=fsync",
];

/// How long Git waits while somebody else writes the same ref. A write is
/// synced, which takes longer on a slow disk than the 100 ms that Git waits
/// by itself. Whoever came second then failed, although nothing was wrong.
const PATIENT: [&str; 4] = [
    "-c",
    "core.filesRefLockTimeout=10000",
    "-c",
    "core.packedRefsTimeout=10000",
];

/// `core.fsync` for a command that writes very many refs, each of which is
/// a file: they're packed into one afterwards, which is synced.
pub(crate) const REFS_LATER: (&str, &str) = ("core.fsync", "loose-object");

/// Static configuration of the runner, taken from `[git]`, `[storage]`, and `[limits]`.
#[derive(Debug, Clone)]
pub struct RunnerConfig {
    /// Absolute path of the Git binary.
    pub git_bin: PathBuf,
    /// Empty directory used as `HOME` and cwd (`<data_dir>/git-home`).
    pub home_dir: PathBuf,
    /// Directory with the managed `pre-receive`/`post-receive` hooks.
    pub hooks_dir: Option<PathBuf>,
    /// `limits.git_max_concurrent`.
    pub max_concurrent: usize,
    /// `limits.git_read_timeout`: default timeout for [`Invocation::output`].
    pub read_timeout: Duration,
    /// Default cap on captured stdout.
    pub max_output_bytes: usize,
    /// `limits.commit_subject_max_bytes`: where texts from commits are cut
    /// in lists (see [`Texts`]).
    pub max_text_bytes: usize,
}

impl RunnerConfig {
    /// Default limits.
    #[must_use]
    pub fn new(git_bin: PathBuf, home_dir: PathBuf) -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            git_bin,
            home_dir,
            hooks_dir: None,
            max_concurrent: 2 * cpus,
            read_timeout: Duration::from_secs(30),
            max_output_bytes: 64 * 1024 * 1024,
            max_text_bytes: 1024,
        }
    }
}

tokio::task_local! {
    /// Set while serving a push's hooks: see [`for_hook`].
    static FOR_HOOK: ();
}

/// Runs `f`, the work of a push's hook (pre-receive, proc-receive,
/// post-receive), with Git processes that don't count against
/// `max_concurrent`. The push's own `receive-pack` holds a permit until
/// its hooks are done, so if the hooks' commands needed permits too,
/// enough simultaneous pushes would hold every permit and wait for each
/// other until the hook timed out. A hook's work is bounded by its push,
/// which is counted. Only the task running `f` is exempt, not tasks it
/// spawns.
pub async fn for_hook<F: Future>(f: F) -> F::Output {
    FOR_HOOK.scope((), f).await
}

/// A permit for one process, unless the current task serves a hook.
async fn permit(sem: &Arc<Semaphore>) -> Result<Option<OwnedSemaphorePermit>, GitError> {
    if FOR_HOOK.try_with(|()| ()).is_ok() {
        return Ok(None);
    }
    Arc::clone(sem)
        .acquire_owned()
        .await
        .map(Some)
        .map_err(|_| GitError::Closed)
}

/// Spawns Git processes under the rules in the module docs. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Runner {
    cfg: Arc<RunnerConfig>,
    sem: Arc<Semaphore>,
    /// Another repository's `objects` directory every command also reads
    /// ([`Runner::reading_objects_of`]).
    alternate: Option<Arc<OsString>>,
    /// The instance attributes file once written ([`ATTRIBUTES`]); `None`
    /// when it couldn't be.
    attributes: Arc<std::sync::OnceLock<Option<PathBuf>>>,
}

/// The instance's attributes: file names mapped to Git's built-in diff
/// drivers, so hunk headers name the enclosing function. Only built-in
/// drivers: none of them runs a command. `*.m` (MATLAB or Objective-C) and
/// `*.inc` are left for repositories to choose.
pub const ATTRIBUTES: &str = "\
*.rs diff=rust
*.py diff=python
*.pyi diff=python
*.go diff=golang
*.java diff=java
*.kt diff=kotlin
*.kts diff=kotlin
*.c diff=cpp
*.h diff=cpp
*.cc diff=cpp
*.cpp diff=cpp
*.cxx diff=cpp
*.hpp diff=cpp
*.hh diff=cpp
*.hxx diff=cpp
*.cs diff=csharp
*.mm diff=objc
*.rb diff=ruby
*.php diff=php
*.pl diff=perl
*.pm diff=perl
*.ex diff=elixir
*.exs diff=elixir
*.f diff=fortran
*.f90 diff=fortran
*.f95 diff=fortran
*.f03 diff=fortran
*.pas diff=pascal
*.pp diff=pascal
*.sh diff=bash
*.bash diff=bash
*.css diff=css
*.scss diff=css
*.html diff=html
*.htm diff=html
*.md diff=markdown
*.markdown diff=markdown
*.tex diff=tex
*.bib diff=bibtex
*.scm diff=scheme
*.ss diff=scheme
*.rkt diff=scheme
*.dts diff=dts
*.dtsi diff=dts
*.adb diff=ada
*.ads diff=ada
";

/// What a process is for; selects the hooks and protocol configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Reads and internal writes: hooks disabled.
    Default,
    /// `receive-pack` for client pushes: managed hooks enabled.
    ReceivePack,
}

impl Runner {
    pub fn new(cfg: RunnerConfig) -> Result<Self, GitError> {
        if !cfg.git_bin.is_absolute() || !cfg.home_dir.is_absolute() {
            return Err(GitError::InvalidArgument(
                "git binary and home must be absolute paths",
            ));
        }
        let permits = cfg.max_concurrent.max(1);
        Ok(Self {
            cfg: Arc::new(cfg),
            sem: Arc::new(Semaphore::new(permits)),
            alternate: None,
            attributes: Arc::default(),
        })
    }

    /// A runner (sharing this one's limits) whose commands also read the
    /// objects of the repository at `other`, for comparing a fork's branch
    /// with another repository of its network without copying anything.
    /// Only for commands that read: anything written could depend on
    /// objects the repository doesn't have.
    pub fn reading_objects_of(&self, other: &Path) -> Result<Self, GitError> {
        let objects = std::fs::canonicalize(other.join("objects"))?;
        Ok(Self {
            alternate: Some(Arc::new(objects.into_os_string())),
            ..self.clone()
        })
    }

    /// `<home>/attributes` with [`ATTRIBUTES`], written once per process
    /// (rewritten when it differs); `None` when it can't be written, so
    /// diffs fall back to Git's default heuristic.
    fn attributes_file(&self) -> Option<&Path> {
        self.attributes
            .get_or_init(|| {
                let path = self.cfg.home_dir.join("attributes");
                if std::fs::read(&path).is_ok_and(|b| b == ATTRIBUTES.as_bytes()) {
                    return Some(path);
                }
                match std::fs::write(&path, ATTRIBUTES) {
                    Ok(()) => Some(path),
                    Err(e) => {
                        tracing::warn!(error = %e, path = %path.display(), "can't write the diff attributes; hunk headers use Git's default");
                        None
                    }
                }
            })
            .as_deref()
    }

    #[must_use]
    pub fn config(&self) -> &RunnerConfig {
        &self.cfg
    }

    /// A Git command without a repository (e.g. `git --version`).
    pub fn global(&self) -> Invocation {
        Invocation::new(self.clone(), None, Mode::Default)
    }

    /// A Git command on the repository at `git_dir` (absolute, derived from an ID).
    pub fn repo(&self, git_dir: &Path) -> Invocation {
        Invocation::new(self.clone(), Some(git_dir.to_path_buf()), Mode::Default)
    }

    /// `receive-pack` for a client push, with the managed hooks enabled.
    pub fn receive_pack(&self, git_dir: &Path) -> Invocation {
        Invocation::new(self.clone(), Some(git_dir.to_path_buf()), Mode::ReceivePack)
    }

    /// Returns the Git version, failing if it's older than [`MIN_GIT_VERSION`].
    pub async fn check_version(&self) -> Result<GitVersion, GitError> {
        let out = self.global().arg("--version").run().await?;
        let text = String::from_utf8_lossy(&out.stdout);
        let version =
            GitVersion::parse(&text).ok_or(GitError::Protocol("unparseable git --version"))?;
        if version < MIN_GIT_VERSION {
            return Err(GitError::UnsupportedVersion {
                found: version.to_string(),
                required: MIN_GIT_VERSION.to_string(),
            });
        }
        Ok(version)
    }
}

/// Collected output of a finished process.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// For logs only; never send to clients.
    pub stderr: Vec<u8>,
}

/// A Git command being built. Arguments are added by Slath code only; user
/// values must come from the validated types in [`crate::args`] and go after
/// `--end-of-options` or `--`.
#[must_use]
pub struct Invocation {
    runner: Runner,
    git_dir: Option<PathBuf>,
    mode: Mode,
    args: Vec<OsString>,
    env: Vec<(&'static str, OsString)>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    max_output: usize,
    texts: Option<Texts>,
    /// Doesn't count against `max_concurrent` (see [`Invocation::uncounted`]).
    uncounted: bool,
}

impl Invocation {
    fn new(runner: Runner, git_dir: Option<PathBuf>, mode: Mode) -> Self {
        let timeout = runner.cfg.read_timeout;
        let max_output = runner.cfg.max_output_bytes;
        let env = runner
            .alternate
            .as_ref()
            .map(|o| ("GIT_ALTERNATE_OBJECT_DIRECTORIES", OsString::clone(o)))
            .into_iter()
            .collect();
        Self {
            runner,
            git_dir,
            mode,
            args: Vec::new(),
            env,
            stdin: None,
            timeout,
            max_output,
            texts: None,
            uncounted: false,
        }
    }

    /// Runs without a permit of `max_concurrent`: for a long-lived reader
    /// (`cat-file --batch-command`) that its owner keeps open while it runs
    /// other commands. Counted, enough such owners at once would hold every
    /// permit and wait for each other forever. A reader lives only as long
    /// as the request or job that opened it, which bounds how many there are.
    pub(crate) const fn uncounted(mut self) -> Self {
        self.uncounted = true;
        self
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }

    /// Adds a Git config override (`-c key=value`) for this invocation.
    /// Only for values Slath computes itself, never user input.
    pub fn config(self, key: &str, value: impl std::fmt::Display) -> Self {
        self.arg("-c").arg(format!("{key}={value}"))
    }

    /// The attributes a diff reads: the instance's ([`ATTRIBUTES`]), then
    /// the repository's `.gitattributes` from the default branch (`HEAD`)
    /// only, so a merge request's own attributes change nothing until
    /// merged. Every command that uses it passes `--no-ext-diff` and
    /// `--no-textconv`, so no attribute makes Git run a command.
    pub fn diff_attributes(self) -> Self {
        let file = self.runner.attributes_file().map(Path::to_path_buf);
        let s = match file {
            Some(f) => self.config("core.attributesFile", f.display()),
            None => self,
        };
        s.config("attr.tree", "HEAD")
    }

    /// Adds a byte-string argument (ref names and paths may be non-UTF-8).
    pub fn arg_bytes(self, arg: &[u8]) -> Self {
        self.arg(OsStr::from_bytes(arg))
    }

    pub fn stdin(mut self, data: Vec<u8>) -> Self {
        self.stdin = Some(data);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output = bytes;
        self
    }

    /// Passes the client's `GIT_PROTOCOL` value through if it is well-formed
    /// (`^version=[12](:[a-z0-9=_-]+)*$`); anything else is dropped.
    pub fn git_protocol(mut self, value: &str) -> Self {
        if is_valid_git_protocol(value) {
            self.env.push(("GIT_PROTOCOL", value.into()));
        }
        self
    }

    /// Runs with the objects of a push that is still in quarantine (during
    /// pre-receive): `object_dir` is the quarantine directory, which must
    /// lie inside `git_dir`'s `objects` directory; the repository's own
    /// objects are its only alternate. Anything else is refused, because the
    /// paths come from the hook (via IPC).
    pub fn quarantine(mut self, git_dir: &Path, object_dir: &Path) -> Result<Self, GitError> {
        let objects = std::fs::canonicalize(git_dir.join("objects"))?;
        let quarantine = std::fs::canonicalize(object_dir)?;
        if quarantine.parent() != Some(objects.as_path())
            || !quarantine
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("tmp_objdir-incoming-"))
        {
            return Err(GitError::InvalidArgument(
                "quarantine directory outside the repository",
            ));
        }
        self.env
            .push(("GIT_OBJECT_DIRECTORY", quarantine.into_os_string()));
        self.env
            .push(("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.into_os_string()));
        Ok(self)
    }

    /// Also reads objects of another repository, for comparing a fork with
    /// its parent without copying anything: `other` is that repository's
    /// directory (derived from its ID). Only for commands that read.
    pub fn read_objects_of(mut self, other: &Path) -> Result<Self, GitError> {
        let objects = std::fs::canonicalize(other.join("objects"))?;
        self.env
            .push(("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.into_os_string()));
        Ok(self)
    }

    /// Cuts the texts from commits in the output as it's read, so that a
    /// list of commits stays small whatever their authors wrote.
    pub(crate) fn cut_texts(mut self, texts: Texts) -> Self {
        self.texts = Some(texts);
        self
    }

    /// Reads `path` as the global Git configuration (instead of none). Used
    /// for import credentials, which must not appear in the argument list
    /// (visible to every local user) but only in the environment and a file
    /// readable by the server's user.
    pub fn global_config_file(mut self, path: &Path) -> Self {
        self.env
            .push(("GIT_CONFIG_GLOBAL", path.as_os_str().to_owned()));
        self
    }

    /// Uses this index instead of the repository's.
    pub(crate) fn index(mut self, index: &Path) -> Self {
        let index = index.as_os_str().to_owned();
        self.env.push(("GIT_INDEX_FILE", index));
        self
    }

    /// Uses this index, and writes new objects to this directory, instead of
    /// those of the repository.
    pub(crate) fn writing_to(mut self, index: &Path, objects: &Path) -> Self {
        let objects = objects.as_os_str().to_owned();
        self.env.push(("GIT_OBJECT_DIRECTORY", objects));
        self.index(index)
    }

    /// Sets the variables `slath hook` needs to reach the server.
    pub fn hook_env(mut self, token: &str, ipc_socket: &Path) -> Self {
        self.env.push(("SLATH_HOOK_TOKEN", token.into()));
        self.env
            .push(("SLATH_IPC", ipc_socket.as_os_str().to_owned()));
        self
    }

    fn command(&self) -> Command {
        let cfg = &self.runner.cfg;
        let mut cmd = Command::new(&cfg.git_bin);
        cmd.env_clear()
            .env("PATH", CHILD_PATH)
            .env("HOME", &cfg.home_dir)
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_ATTR_NOSYSTEM", "1");
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        cmd.current_dir(&cfg.home_dir);
        if let Some(dir) = &self.git_dir {
            let mut a = OsString::from("--git-dir=");
            a.push(dir);
            cmd.arg(a);
        }
        let hooks = match (self.mode, &cfg.hooks_dir) {
            (Mode::ReceivePack, Some(dir)) => dir.as_os_str().to_owned(),
            _ => OsString::from("/dev/null"),
        };
        let mut hooks_arg = OsString::from("core.hooksPath=");
        hooks_arg.push(hooks);
        cmd.arg("-c").arg(hooks_arg);
        cmd.args(["-c", "core.fsmonitor=false", "-c", "protocol.allow=never"]);
        cmd.args(DURABLE);
        cmd.args(PATIENT);
        cmd.args(&self.args);
        cmd.process_group(0).kill_on_drop(true);
        cmd
    }

    /// Spawns the process with piped stdio for streaming use (transport,
    /// long-lived `cat-file`). The caller enforces its own I/O timeouts; the
    /// process group is killed when the returned [`GitChild`] is dropped.
    pub async fn spawn(self) -> Result<GitChild, GitError> {
        let permit = if self.uncounted {
            None
        } else {
            permit(&self.runner.sem).await?
        };
        let mut cmd = self.command();
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = cmd.spawn()?;
        let group = ProcessGroup::new(&child);
        Ok(GitChild {
            child,
            group,
            _permit: permit,
        })
    }

    /// Spawns the process attached to the given stdin, stdout, and stderr
    /// (used for SSH, where they are the SSH channel passed in by
    /// `ssh-serve`). This process keeps no copies of them.
    pub async fn spawn_attached(self, stdio: [OwnedFd; 3]) -> Result<GitChild, GitError> {
        let permit = permit(&self.runner.sem).await?;
        let mut cmd = self.command();
        let [stdin, stdout, stderr] = stdio;
        cmd.stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        let child = cmd.spawn()?;
        drop(cmd);
        let group = ProcessGroup::new(&child);
        Ok(GitChild {
            child,
            group,
            _permit: permit,
        })
    }

    /// Runs to completion and returns the output whatever the exit status.
    /// Exceeding the timeout or the output cap kills the process group and
    /// returns [`GitError::Limit`].
    pub async fn output(mut self) -> Result<Output, GitError> {
        let timeout = self.timeout;
        let max_output = self.max_output;
        let cut = self
            .texts
            .map(|t| TextCutter::new(t, self.runner.cfg.max_text_bytes));
        let input = self.stdin.take();
        let mut child = self.spawn().await?;
        let (stdin, stdout, stderr) = child.take_stdio()?;

        let io = async {
            let write = async move {
                let mut stdin = stdin;
                if let Some(data) = input {
                    // The child may exit without reading everything; that's
                    // reported through its exit status, not as a write error.
                    let _ = stdin.write_all(&data).await;
                }
                drop(stdin);
                Ok::<(), GitError>(())
            };
            let (_, out, err) = tokio::try_join!(
                write,
                read_capped(stdout, max_output, cut),
                read_stderr(stderr)
            )?;
            let status = child.child.wait().await?;
            child.group.reaped();
            Ok::<_, GitError>(Output {
                status,
                stdout: out,
                stderr: err,
            })
        };
        match tokio::time::timeout(timeout, io).await {
            Ok(result) => result,
            Err(_) => Err(GitError::Limit(LimitKind::Timeout)),
        }
        // On error paths `child` is dropped here, which kills the group.
    }

    /// Like [`Invocation::output`], but a non-zero exit is an error. Git's
    /// message is logged with the subcommand (never the whole command line,
    /// which can hold paths and URLs), credentials in URLs masked; the
    /// error itself doesn't carry it to clients.
    pub async fn run(self) -> Result<Output, GitError> {
        let command = subcommand(&self.args);
        let out = self.output().await?;
        if out.status.success() {
            Ok(out)
        } else {
            tracing::warn!(
                command,
                status = %out.status,
                stderr = %log_text(&out.stderr),
                "git failed"
            );
            Err(GitError::Failed {
                status: out.status,
                stderr: out.stderr,
            })
        }
    }
}

/// The Git subcommand of `args` (the first argument that isn't an option
/// or the value of `-c`), for logs.
fn subcommand(args: &[OsString]) -> String {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-c" || a == "-C" {
            it.next();
        } else if !a.to_string_lossy().starts_with('-') {
            return a.to_string_lossy().into_owned();
        }
    }
    String::new()
}

/// Git's stderr for a log line: trimmed, at most 2,000 characters, with
/// the user information of URLs (`https://user:token@host`) masked.
fn log_text(stderr: &[u8]) -> String {
    const MAX: usize = 2000;
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    let mut out = String::with_capacity(text.len().min(MAX));
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        rest = &rest[i + 3..];
        let authority = rest.find(['/', ' ', '\n', '\'', '"']).unwrap_or(rest.len());
        if let Some(at) = rest[..authority].rfind('@') {
            out.push_str("***");
            rest = &rest[at..];
        }
    }
    out.push_str(rest);
    if out.chars().count() > MAX {
        out = out.chars().take(MAX).collect::<String>() + "…";
    }
    out
}

fn is_valid_git_protocol(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("version=") else {
        return false;
    };
    let mut parts = rest.split(':');
    if !matches!(parts.next(), Some("1" | "2")) {
        return false;
    }
    parts.all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"=_-".contains(&b))
    })
}

/// Reads all of stdout, with its texts cut if `cut` says how. More than
/// `cap` bytes after that is an error.
async fn read_capped(
    mut r: impl AsyncRead + Unpin,
    cap: usize,
    mut cut: Option<TextCutter>,
) -> Result<Vec<u8>, GitError> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut chunk).await?;
        if n == 0 {
            return Ok(buf);
        }
        if let Some(cut) = &mut cut {
            cut.push(&chunk[..n], &mut buf);
        } else if buf.len() + n <= cap {
            buf.extend_from_slice(&chunk[..n]);
        } else {
            return Err(GitError::Limit(LimitKind::Output));
        }
        if buf.len() > cap {
            return Err(GitError::Limit(LimitKind::Output));
        }
    }
}

/// Which fields of a command's output are texts from commits (subjects,
/// names, addresses), which can be as long as their author likes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Texts {
    /// The bytes that end a field.
    pub ends: &'static [u8],
    /// Whether a field is such a text, by its place in the output (from 0)
    /// and its first byte.
    pub is_text: fn(usize, u8) -> bool,
}

/// What of the current field is still kept.
#[derive(Debug, Clone, Copy)]
enum Keep {
    All,
    AtMost(usize),
    Nothing,
}

/// Keeps at most `max` bytes of each text, whole characters only, and ends
/// a text it cut with an ellipsis.
#[derive(Debug)]
struct TextCutter {
    texts: Texts,
    max: usize,
    /// The place of the current field in the output.
    field: usize,
    /// `None` before the first byte of the field.
    keep: Option<Keep>,
}

impl TextCutter {
    /// The shortest limit: other lines of `git blame` have to fit.
    const MIN: usize = 256;

    fn new(texts: Texts, max: usize) -> Self {
        Self {
            texts,
            max: max.max(Self::MIN),
            field: 0,
            keep: None,
        }
    }

    fn push(&mut self, mut chunk: &[u8], out: &mut Vec<u8>) {
        while let Some(&first) = chunk.first() {
            let keep = *self.keep.get_or_insert_with(|| {
                if (self.texts.is_text)(self.field, first) {
                    Keep::AtMost(self.max)
                } else {
                    Keep::All
                }
            });
            let end = match self.texts.ends {
                &[a] => memchr::memchr(a, chunk),
                &[a, b] => memchr::memchr2(a, b, chunk),
                ends => chunk.iter().position(|b| ends.contains(b)),
            };
            let piece = &chunk[..end.unwrap_or(chunk.len())];
            match keep {
                Keep::All => out.extend_from_slice(piece),
                Keep::AtMost(n) if piece.len() <= n => {
                    out.extend_from_slice(piece);
                    self.keep = Some(Keep::AtMost(n - piece.len()));
                }
                Keep::AtMost(n) => {
                    out.extend_from_slice(&piece[..n]);
                    out.truncate(out.len() - split_char(out));
                    out.extend_from_slice("…".as_bytes());
                    self.keep = Some(Keep::Nothing);
                }
                Keep::Nothing => {}
            }
            let Some(end) = end else { return };
            out.push(chunk[end]);
            self.field += 1;
            self.keep = None;
            chunk = &chunk[end + 1..];
        }
    }
}

/// How many bytes at the end of `text` are the start of a UTF-8 character
/// whose rest is missing.
fn split_char(text: &[u8]) -> usize {
    for (i, b) in text.iter().rev().take(3).enumerate() {
        let len = match b {
            0x80..=0xBF => continue,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        return if len > i + 1 { i + 1 } else { 0 };
    }
    0
}

/// Reads all of stderr but keeps only the first [`STDERR_CAP`] bytes, so a
/// chatty process never blocks on a full pipe.
pub(crate) async fn read_stderr(mut r: impl AsyncRead + Unpin) -> Result<Vec<u8>, GitError> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 8 * 1024];
    loop {
        let n = r.read(&mut chunk).await?;
        if n == 0 {
            return Ok(buf);
        }
        let keep = n.min(STDERR_CAP.saturating_sub(buf.len()));
        buf.extend_from_slice(&chunk[..keep]);
    }
}

/// Kills the whole process group of a child unless it was reaped normally.
#[derive(Debug)]
struct ProcessGroup {
    pgid: Option<Pid>,
}

impl ProcessGroup {
    fn new(child: &Child) -> Self {
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(Pid::from_raw);
        Self { pgid }
    }

    /// The leader exited and was waited for; don't signal its (possibly
    /// reused) process group ID any more.
    fn reaped(&mut self) {
        self.pgid = None;
    }

    fn kill(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            // ESRCH just means the group is already gone.
            let _ = killpg(pgid, Signal::SIGKILL);
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A running Git process. Dropping it kills the process group.
#[derive(Debug)]
pub struct GitChild {
    child: Child,
    group: ProcessGroup,
    _permit: Option<OwnedSemaphorePermit>,
}

impl GitChild {
    /// Takes the piped stdin, stdout, and stderr handles.
    pub fn take_stdio(&mut self) -> Result<(ChildStdin, ChildStdout, ChildStderr), GitError> {
        match (
            self.child.stdin.take(),
            self.child.stdout.take(),
            self.child.stderr.take(),
        ) {
            (Some(i), Some(o), Some(e)) => Ok((i, o, e)),
            _ => Err(GitError::Protocol("stdio already taken")),
        }
    }

    /// Waits for the process to exit.
    pub async fn wait(&mut self) -> Result<ExitStatus, GitError> {
        let status = self.child.wait().await?;
        self.group.reaped();
        Ok(status)
    }

    /// Kills the process group immediately.
    pub fn kill(&mut self) {
        self.group.kill();
    }
}

#[cfg(test)]
mod log_tests {
    use super::{log_text, subcommand};
    use std::ffi::OsString;

    #[test]
    fn logs_name_the_subcommand_only() {
        let args: Vec<OsString> = [
            "-c",
            "protocol.version=2",
            "fetch",
            "--quiet",
            "/srv/repo.git",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(subcommand(&args), "fetch");
    }

    #[test]
    fn logs_mask_credentials_in_urls() {
        let got =
            log_text(b"fatal: unable to access 'https://bob:s3cret@git.example.org/x.git/': 403\n");
        assert_eq!(
            got,
            "fatal: unable to access 'https://***@git.example.org/x.git/': 403"
        );
        assert!(!log_text(b"see https://user:tok@h and ssh://git@h/x").contains("tok"));
        assert_eq!(
            log_text(b"  error: cannot lock ref  \n"),
            "error: cannot lock ref"
        );
        assert_eq!(log_text(&[b'x'; 3000]).chars().count(), 2001);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `input` with its texts cut, read in pieces of `size` bytes.
    fn cut(input: &[u8], size: usize, texts: Texts) -> Vec<u8> {
        let mut cutter = TextCutter::new(texts, 0);
        let mut out = Vec::new();
        for piece in input.chunks(size) {
            cutter.push(piece, &mut out);
        }
        out
    }

    #[test]
    fn long_texts_are_cut_and_the_rest_is_kept() {
        let records = Texts {
            ends: b"\0",
            is_text: |i, _| i % 3 == 1,
        };
        let long = "x".repeat(1000);
        let max = "x".repeat(TextCutter::MIN);
        let input = format!("{long}\0{long}\0b\0\0\0\0a\0{max}\0c");
        let want = format!("{long}\0{max}…\0b\0\0\0\0a\0{max}\0c");
        for size in [1, 7, 256, 4096] {
            let got = cut(input.as_bytes(), size, records);
            assert_eq!(String::from_utf8(got).unwrap(), want, "{size}");
        }
        // By the first byte: a line of code stays whole.
        let lines = Texts {
            ends: b"\n",
            is_text: |_, first| first != b'\t',
        };
        let got = cut(format!("{long}\n\t{long}\n").as_bytes(), 100, lines);
        assert_eq!(got, format!("{max}…\n\t{long}\n").as_bytes());
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        let all = Texts {
            ends: b"\0",
            is_text: |_, _| true,
        };
        for c in ["é", "€", "🦀"] {
            for shift in 0..4 {
                let input = "x".repeat(shift) + &c.repeat(300);
                for size in [1, 3, 4096] {
                    let got = String::from_utf8(cut(input.as_bytes(), size, all)).unwrap();
                    assert!(got.ends_with(&format!("{c}…")), "{c} {shift} {size}");
                    assert!(got.len() <= TextCutter::MIN + 3, "{c} {shift} {size}");
                    assert!(got.len() > TextCutter::MIN - 4, "{c} {shift} {size}");
                }
            }
        }
        // Bytes that aren't UTF-8 are cut, too.
        assert_eq!(cut(&[0x80; 1000], 9, all).len(), TextCutter::MIN + 3);
    }

    #[test]
    fn git_protocol_values() {
        for ok in [
            "version=2",
            "version=1",
            "version=2:object-format=sha1",
            "version=2:a:b_c",
        ] {
            assert!(is_valid_git_protocol(ok), "{ok}");
        }
        for bad in [
            "",
            "version=3",
            "version=2:",
            "version=2::x",
            "version=2:A",
            "version=2\n",
            "x=1",
        ] {
            assert!(!is_valid_git_protocol(bad), "{bad:?}");
        }
    }
}
