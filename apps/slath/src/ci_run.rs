// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci run`: runs what an event would start, on this machine and
//! without the server. What runs is decided by the server's code, and how
//! by the runner's.

mod prepare;
mod show;
mod space;
mod work;

use std::fs::File;
use std::io::{IsTerminal, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use slath_ci::preview::{Fate, JobPreview, Preview};
use slath_runner_lib::config::{Config, ContainerConfig, EngineName, machine_memory};
use slath_runner_lib::engine::IMAGE;
use slath_runner_lib::git::Git;
use slath_runner_lib::job::Way;
use slath_runner_lib::space::Storage;
use slath_runner_lib::steps::Machine;
use slath_runner_lib::store::Local;
use slath_workflow::plan::Outcome;

use self::show::Show;
use self::space::Space;
use crate::ci_event::Happens;
use crate::ci_plan::report::report;
use crate::output::{OutputFormat, fail, runtime};

#[derive(Debug, clap::Args)]
pub struct Asked {
    /// Only these workflows: the name of a file, or what it's called
    /// (default: all that the event starts).
    workflows: Vec<String>,
    /// Only this job, and those it needs; may be repeated.
    #[arg(long = "job", value_name = "ID")]
    only: Vec<String>,
    #[command(flatten)]
    happens: Happens,
    /// An input for `--event manual`; may be repeated.
    #[arg(long = "input", value_name = "NAME=VALUE")]
    inputs: Vec<String>,
    /// A file with secrets, a line `NAME=VALUE` for each. Nobody else may
    /// be able to read it.
    #[arg(long, value_name = "FILE")]
    secrets: Option<PathBuf>,
    /// Keep artifacts in this directory, instead of only for later jobs.
    #[arg(long, value_name = "DIRECTORY")]
    artifacts: Option<PathBuf>,
    /// How many jobs run at once (default: one for each 4 GiB of memory).
    #[arg(long, value_name = "COUNT")]
    jobs: Option<NonZeroUsize>,
    /// Run the steps on this machine itself, with your rights. Nothing
    /// keeps them from your files.
    #[arg(long, conflicts_with_all = ["engine", "image", "may_change_users", "may_build_images"])]
    host: bool,
    /// What runs the containers (default: Podman if it's there).
    #[arg(long, value_enum)]
    engine: Option<Engine>,
    /// The image for jobs that name none.
    #[arg(long, default_value = IMAGE)]
    image: String,
    /// Let package managers and databases change users in a container.
    #[arg(long)]
    may_change_users: bool,
    /// Let jobs build images with Buildah, which includes changing users.
    /// Only with rootless Podman.
    #[arg(long)]
    may_build_images: bool,
    #[arg(long, value_enum, default_value_t)]
    output: OutputFormat,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Engine {
    Podman,
    Docker,
}

/// Runs the jobs; fails unless the run would pass on the server.
pub fn run(asked: &Asked) -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .without_time()
        .with_target(false)
        .try_init();
    match go(asked) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => fail(asked.output, &message),
    }
}

fn go(asked: &Asked) -> Result<bool, String> {
    let space = Space::new()?;
    let prepare = prepare::prepare(asked, space.path());
    let mut prepared = runtime()?.block_on(prepare)?;
    let previews: Vec<&Preview> = prepared.workflows.iter().map(|w| &w.preview).collect();
    let names = previews.iter().flat_map(|p| p.names());
    let names: Vec<&str> = names.collect();
    let mut show = Show::new(asked.output, &names, previews.len() > 1);
    show.plan(&report(&prepared.situation, &previews), &prepared.notes);
    // One whose files haven't changed is only in the plan.
    prepared.workflows.retain(|w| !w.preview.is_left_out);
    let workflows = &mut prepared.workflows;
    if workflows.is_empty() {
        show.finish(true, None);
        return Ok(true);
    }

    let jobs = asked.jobs.map_or_else(usual_jobs, NonZeroUsize::get);
    let jobs = jobs.min(most_jobs(workflows));
    let caches = space.caches(&prepared.root);
    let kept = asked.artifacts.as_ref();
    let artifacts = kept
        .cloned()
        .unwrap_or_else(|| space.path().join("artifacts"));
    let has_many = workflows.len() > 1;
    let store = |workflow: &prepare::Workflow| {
        // Two workflows may use the same name, as on the server.
        let path = PathBuf::from(&workflow.preview.path);
        let stem = path.file_stem().filter(|_| has_many).unwrap_or_default();
        Local::new(artifacts.join(stem), caches.clone())
    };
    let tools = work::Tools {
        run: space.id().to_owned(),
        stores: workflows.iter().map(store).collect(),
        way: way(asked, &space, jobs, &mut show)?,
        machine: Machine::here("local".to_owned()),
        git: Git {
            server: prepared.server,
            directory: space.path().join("git"),
            ca_file: None,
            keeps_copies: false,
        },
        secrets: prepared.secrets,
        jobs,
    };
    let outcomes = work::work(workflows, &tools, &mut show);
    if let Way::Containers { engine, .. } = &tools.way
        && let Err(e) = engine.remove_leftovers()
    {
        tracing::warn!("not everything of this run could be removed: {e}");
    }
    let is_fine =
        |outcome: &Option<Outcome>| matches!(outcome, Some(Outcome::Success | Outcome::Skipped));
    let is_fine = outcomes?.iter().all(is_fine);
    let kept = kept.filter(|path| path.exists());
    show.finish(
        is_fine,
        kept.map(|path| path.display().to_string()).as_deref(),
    );
    Ok(is_fine)
}

/// The most jobs that there can be. So a single one gets all that there is.
fn most_jobs(workflows: &[prepare::Workflow]) -> usize {
    let jobs = workflows
        .iter()
        .flat_map(|w| w.preview.result.iter().flatten());
    let count = |job: &JobPreview| match &job.fate {
        Fate::Runs(all) => all.len(),
        Fate::Fails(_) => 0,
        Fate::Skipped {
            runs_after_failure: false,
            ..
        } => 0,
        // Nobody knows yet how many a matrix makes.
        _ => usize::MAX,
    };
    let sum = jobs.map(count).fold(0, usize::saturating_add);
    sum.max(1)
}

/// A job may need a few GiB, and nobody wants their machine to stop.
fn usual_jobs() -> usize {
    let by_memory = machine_memory() / (4 * 1024 * 1024 * 1024);
    let by_memory = usize::try_from(by_memory).unwrap_or(usize::MAX);
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    by_memory.clamp(1, processors)
}

fn way(asked: &Asked, space: &Space, jobs: usize, show: &mut Show) -> Result<Way, String> {
    let this = std::env::current_exe().map_err(|e| format!("where is this program? {e}"))?;
    if asked.host {
        return Ok(Way::Host {
            directory: space.jobs(),
            helper: this,
        });
    }
    let config = Config {
        jobs: u32::try_from(jobs).unwrap_or(u32::MAX),
        state_dir: space.path().to_owned(),
        ca_file: None,
        container: ContainerConfig {
            may_change_users: asked.may_change_users,
            may_build_images: asked.may_build_images,
            ..ContainerConfig::default()
        },
    };
    let engine = asked.engine.map(|engine| match engine {
        Engine::Podman => EngineName::Podman.into(),
        Engine::Docker => EngineName::Docker.into(),
    });
    let engine = space.engine(engine)?;
    let layout = engine.layout().map_err(|e| e.to_string())?;
    engine.can_give(&layout, &config.limits())?;
    let helper = helper(&this).unwrap_or_else(|| {
        show.hint = Some(NO_RUNNER);
        this
    });
    let files = engine.stage(space.path(), &helper, layout.shares_images && jobs > 1);
    Ok(Way::Containers {
        storage: Storage::new(layout.root),
        limits: config.limits(),
        files: files.map_err(|e| format!("{}: {e}", space.path().display()))?,
        image: asked.image.clone(),
        engine,
    })
}

/// Why a container may not even start.
const NO_RUNNER: &str = "This `slath` needs a C library that not every image has. Put \
     `slath-runner` of the same version beside it or on your PATH: it needs none";

/// The program that works inside the containers, if there's one that needs
/// nothing of an image: this one or an installed runner.
fn helper(this: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let beside = this.parent().map(PathBuf::from);
    let all = beside.into_iter().chain(std::env::split_paths(&path));
    let all = all.filter(|directory| directory.is_absolute());
    let runners = all.map(|directory| directory.join("slath-runner"));
    let is_same = |runner: &PathBuf| {
        let asked = std::process::Command::new(runner).arg("--version").output();
        let expected = concat!("slath-runner ", env!("CARGO_PKG_VERSION"));
        asked.is_ok_and(|out| out.stdout.trim_ascii() == expected.as_bytes())
    };
    let mut runners = runners.filter(|runner| needs_nothing(runner));
    if needs_nothing(this) {
        Some(this.to_owned())
    } else {
        runners.find(is_same)
    }
}

/// Whether a program loads no libraries of the system, by the headers of
/// its file.
fn needs_nothing(program: &Path) -> bool {
    /// The entry that names what loads the libraries.
    const INTERPRETER: [u8; 4] = 3_u32.to_le_bytes();
    let read = || {
        let mut file = File::open(program)?;
        let mut header = [0; 64];
        file.read_exact(&mut header)?;
        let number = |at: usize| usize::from(u16::from_le_bytes([header[at], header[at + 1]]));
        let (size, count) = (number(54), number(56));
        let start = header[32..40].iter().rev();
        let start = start.fold(0, |sum, byte| (sum << 8) | u64::from(*byte));
        file.seek(SeekFrom::Start(start))?;
        let mut table = vec![0; size * count];
        file.read_exact(&mut table)?;
        let mut entries = table.chunks(size.max(1));
        let is_program = header.starts_with(b"\x7fELF\x02\x01") && count > 0;
        Ok::<_, std::io::Error>(is_program && !entries.any(|e| e.starts_with(&INTERPRETER)))
    };
    read().unwrap_or(false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A program with these entries in its table.
    fn program(entries: &[u8]) -> tempfile::NamedTempFile {
        let mut header = [0; 64];
        header[..6].copy_from_slice(b"\x7fELF\x02\x01");
        header[32] = 64;
        header[54] = 56;
        header[56] = u8::try_from(entries.len()).unwrap();
        let table = entries.iter().flat_map(|kind| {
            let mut entry = [0; 56];
            entry[0] = *kind;
            entry
        });
        let file = tempfile::NamedTempFile::new().unwrap();
        let all: Vec<u8> = header.into_iter().chain(table).collect();
        std::fs::write(file.path(), all).unwrap();
        file
    }

    #[test]
    fn conf_ci_21_a_program_says_whether_it_needs_libraries() {
        assert!(needs_nothing(program(&[6, 1, 2]).path()));
        assert!(!needs_nothing(program(&[6, 3, 1]).path()));
        assert!(!needs_nothing(program(&[]).path()));
        assert!(!needs_nothing(Path::new("/none")));
        assert!(!needs_nothing(Path::new(env!("CARGO_MANIFEST_DIR"))));
    }
}
