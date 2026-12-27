// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository storage on disk.
//!
//! Paths come only from repository IDs, never from user-visible names.

use std::path::{Path, PathBuf};

use slath_core::ids::RepoId;

use crate::args::RefName;
use crate::durable;
use crate::error::GitError;
use crate::object::{ObjectId, ObjectReader, ObjectType};
use crate::runner::{REFS_LATER, Runner};

/// Per-repository config written at creation. Ref policy lives in the hooks,
/// so Git itself allows non-fast-forwards and deletions.
pub const REPO_CONFIG: &[(&str, &str)] = &[
    ("core.logAllRefUpdates", "true"),
    // Every object entering the repository is checked: pushes and the
    // internal fetches for forks and merge requests alike.
    ("transfer.fsckObjects", "true"),
    // Push options could become a side channel around policy; none are used.
    ("receive.advertisePushOptions", "false"),
    ("receive.denyNonFastForwards", "false"),
    ("receive.denyDeletes", "false"),
    ("transfer.hideRefs", "refs/slath"),
    ("gc.auto", "0"),
    ("uploadpack.allowFilter", "true"),
    // Partial clones by `blob:none`, `blob:limit`, and `tree:0`, but not by
    // `sparse:oid`, which makes the server read a blob the client names.
    ("uploadpackfilter.sparse:oid.allow", "false"),
    ("uploadpack.allowAnySHA1InWant", "false"),
];

/// The object format every new repository is created with, whatever Git's
/// defaults are. Git 3.0 makes SHA-256 the default for new repositories,
/// and Slath stores and checks object IDs as SHA-1 (40 hex digits)
/// everywhere; a fork links its parent's packs, so it needs the parent's
/// object format.
pub const OBJECT_FORMAT_ARG: &str = "--object-format=sha1";

/// How a repository stores its refs: Git's loose refs and `packed-refs`
/// (`files`), or `reftable`. Git 3.0 makes reftable the default for new
/// repositories, so Slath always names the one it wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefFormat {
    Files,
    Reftable,
}

impl RefFormat {
    /// Git's name for it (`--ref-format`, `rev-parse --show-ref-format`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Reftable => "reftable",
        }
    }

    /// Parses Git's name for a ref format.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "files" => Some(Self::Files),
            "reftable" => Some(Self::Reftable),
            _ => None,
        }
    }

    fn init_arg(self) -> String {
        format!("--ref-format={}", self.as_str())
    }
}

/// The ref format of an existing repository.
pub async fn ref_format(runner: &Runner, git_dir: &Path) -> Result<RefFormat, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["rev-parse", "--show-ref-format"])
        .run()
        .await?;
    std::str::from_utf8(out.stdout.trim_ascii_end())
        .ok()
        .and_then(RefFormat::parse)
        .ok_or(GitError::Protocol("unknown ref format"))
}

/// Version of [`REPO_CONFIG`]. Bump it when the config changes: a
/// background migration named after it re-applies the config to every
/// existing repository (`slath.configVersion` records what a repository has).
pub const REPO_CONFIG_VERSION: u32 = 2;

/// Writes [`REPO_CONFIG`] and the config version into a repository unless
/// it already has the current version. Returns whether it wrote anything.
pub async fn apply_config(runner: &Runner, git_dir: &Path) -> Result<bool, GitError> {
    let current = runner
        .repo(git_dir)
        .args(["config", "get", "slath.configVersion"])
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    if current.as_deref().map(str::trim) == Some(REPO_CONFIG_VERSION.to_string().as_str()) {
        return Ok(false);
    }
    for (key, value) in REPO_CONFIG {
        runner
            .repo(git_dir)
            .args(["config", "set", key, value])
            .run()
            .await?;
    }
    runner
        .repo(git_dir)
        .args(["config", "set", "slath.configVersion"])
        .arg(REPO_CONFIG_VERSION.to_string())
        .run()
        .await?;
    Ok(true)
}

/// `<data_dir>/repos/<id[0..2]>/<id>.git`.
#[must_use]
pub fn repo_path(data_dir: &Path, id: RepoId) -> PathBuf {
    let id = id.to_string();
    data_dir
        .join("repos")
        .join(&id[..2])
        .join(format!("{id}.git"))
}

/// Creates a bare repository for `id` with the files ref format. It's
/// initialized under `<data_dir>/repos/.tmp/` and renamed into place, so a
/// crash never leaves a half-initialized repository at the final path. Fails
/// if it already exists.
pub async fn create_bare(
    runner: &Runner,
    data_dir: &Path,
    id: RepoId,
    default_branch: &str,
) -> Result<PathBuf, GitError> {
    create_bare_with(runner, data_dir, id, default_branch, RefFormat::Files).await
}

/// [`create_bare`] with the given ref format.
pub async fn create_bare_with(
    runner: &Runner,
    data_dir: &Path,
    id: RepoId,
    default_branch: &str,
    ref_format: RefFormat,
) -> Result<PathBuf, GitError> {
    let branch = RefName::branch(default_branch.as_bytes()).map_err(GitError::InvalidArgument)?;
    let final_path = repo_path(data_dir, id);
    if final_path.exists() {
        return Err(GitError::InvalidArgument("repository already exists"));
    }
    let tmp_root = data_dir.join("repos").join(".tmp");
    tokio::fs::create_dir_all(&tmp_root).await?;
    let tmp = tmp_root.join(format!("{id}.git"));
    if tmp.exists() {
        // Leftover from a crash during an earlier attempt.
        tokio::fs::remove_dir_all(&tmp).await?;
    }
    let mut initial = std::ffi::OsString::from("--initial-branch=");
    initial.push(std::ffi::OsStr::new(
        std::str::from_utf8(&branch.as_bytes()["refs/heads/".len()..])
            .map_err(|_| GitError::InvalidArgument("default branch must be UTF-8"))?,
    ));
    runner
        .repo(&tmp)
        .args(["init", "--bare", "--quiet", OBJECT_FORMAT_ARG])
        .arg(ref_format.init_arg())
        .arg(initial)
        .run()
        .await?;
    apply_config(runner, &tmp).await?;
    durable::sync_repo(&tmp).await;
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::rename(&tmp, &final_path).await?;
    durable::sync_name(&final_path).await;
    Ok(final_path)
}

/// Whether a directory tree holds only directories and regular files: no
/// symlinks or other special files, which a local clone would follow or
/// copy into another repository.
fn only_plain_files(dir: &Path) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let t = entry.file_type()?;
        if t.is_dir() {
            if !only_plain_files(&entry.path())? {
                return Ok(false);
            }
        } else if !t.is_file() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Hardlinks (or copies, across filesystems) the parent's regular packs
/// into `to`: each pack's index first, then the pack, so a pack that
/// vanishes meanwhile (a concurrent gc) is skipped whole. Cruft packs (a
/// `.mtimes` file) hold only unreachable objects and aren't linked; loose
/// objects aren't either.
fn link_packs(from: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok(());
    };
    std::fs::create_dir_all(to)?;
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "pack") || !path.is_file() {
            continue;
        }
        if path.with_extension("mtimes").exists() || path.with_extension("promisor").exists() {
            continue;
        }
        let mut linked = Vec::new();
        let mut ok = true;
        for ext in ["idx", "rev", "bitmap", "pack"] {
            let src = path.with_extension(ext);
            if ext != "idx" && ext != "pack" && !src.exists() {
                continue;
            }
            let Some(name) = src.file_name() else {
                ok = false;
                break;
            };
            let dst = to.join(name);
            if std::fs::hard_link(&src, &dst)
                .or_else(|_| {
                    std::fs::copy(&src, &dst)?;
                    std::fs::File::open(&dst)?.sync_all()
                })
                .is_err()
            {
                ok = false;
                break;
            }
            linked.push(dst);
        }
        if !ok {
            for f in linked {
                let _ = std::fs::remove_file(f);
            }
        }
    }
    Ok(())
}

/// Replaces the (empty) repository of `id` with a copy of `parent`'s
/// branches and tags (or only `branch`, with the tags in its history).
///
/// Git serves any object a repository holds to whoever asks for it by ID
/// (protocol v2 has no reachability check), so a fork must not hold
/// objects only the parent's deleted refs reached. The parent's regular
/// packs are hardlinked (copied across filesystems); its loose objects and
/// cruft packs, where unreachable objects end up, aren't. A local fetch
/// then brings what's missing, sending only objects reachable from the
/// copied refs. Unreachable objects inside a regular pack (from a recent
/// push whose branch was deleted before the parent's next gc) remain
/// possible. Internal and merge request refs never come along. The copy is
/// made under `<data_dir>/repos/.tmp/` and swapped into place.
pub async fn fork_clone(
    runner: &Runner,
    data_dir: &Path,
    parent: &Path,
    id: RepoId,
    branch: Option<&str>,
) -> Result<PathBuf, GitError> {
    let objects = parent.join("objects");
    let plain = tokio::task::spawn_blocking(move || only_plain_files(&objects))
        .await
        .map_err(|e| GitError::Io(std::io::Error::other(e)))??;
    if !plain {
        return Err(GitError::InvalidArgument(
            "the parent's object store holds something other than plain files",
        ));
    }
    let branch = branch
        .map(|b| RefName::branch(b.as_bytes()).map_err(GitError::InvalidArgument))
        .transpose()?;
    let final_path = repo_path(data_dir, id);
    let tmp_root = data_dir.join("repos").join(".tmp");
    tokio::fs::create_dir_all(&tmp_root).await?;
    let tmp = tmp_root.join(format!("{id}.fork.git"));
    let old = tmp_root.join(format!("{id}.empty.git"));
    for leftover in [&tmp, &old] {
        if leftover.exists() {
            tokio::fs::remove_dir_all(leftover).await?;
        }
    }
    runner
        .repo(&tmp)
        .args(["init", "--bare", "--quiet", OBJECT_FORMAT_ARG])
        .arg(RefFormat::Files.init_arg())
        .run()
        .await?;
    apply_config(runner, &tmp).await?;
    let (from, to) = (parent.join("objects/pack"), tmp.join("objects/pack"));
    tokio::task::spawn_blocking(move || link_packs(&from, &to))
        .await
        .map_err(|e| GitError::Io(std::io::Error::other(e)))??;

    // Refs whose history the linked packs already hold completely are
    // written directly; the fetch below then only negotiates the rest.
    let wanted: Vec<&[u8]> = match &branch {
        Some(b) => vec![b.as_bytes()],
        None => vec![b"refs/heads", b"refs/tags"],
    };
    let mut list = runner
        .repo(parent)
        .args(["for-each-ref", "--format=%(objectname) %(refname)"]);
    for w in &wanted {
        list = list.arg_bytes(w);
    }
    let listed = list.run().await?.stdout;
    let tips: Vec<(&[u8], &[u8])> = listed
        .split(|c| *c == b'\n')
        .filter_map(|l| {
            let sp = l.iter().position(|c| *c == b' ')?;
            Some((&l[..sp], &l[sp + 1..]))
        })
        .collect();
    if !tips.is_empty() {
        let mut stdin = Vec::new();
        for (oid, _) in &tips {
            stdin.extend_from_slice(oid);
            stdin.push(b'\n');
        }
        let complete = runner
            .repo(&tmp)
            .args([
                "rev-list",
                "--objects",
                "--quiet",
                "--use-bitmap-index",
                "--stdin",
            ])
            .stdin(stdin)
            .timeout(std::time::Duration::from_secs(3600))
            .output()
            .await?
            .status
            .success();
        if complete {
            let mut script = Vec::new();
            for (oid, name) in &tips {
                script.extend_from_slice(b"create ");
                script.extend_from_slice(name);
                script.push(b' ');
                script.extend_from_slice(oid);
                script.push(b'\n');
            }
            runner
                .repo(&tmp)
                .config(REFS_LATER.0, REFS_LATER.1)
                .args(["update-ref", "--stdin"])
                .stdin(script)
                .run()
                .await?;
        }
    }
    let mut fetch = runner
        .repo(&tmp)
        .config("protocol.file.allow", "always")
        .config(REFS_LATER.0, REFS_LATER.1)
        .args(["fetch", "--quiet", "--no-write-fetch-head", "--"])
        .arg(parent);
    match &branch {
        Some(b) => {
            let mut spec = b"+".to_vec();
            spec.extend_from_slice(b.as_bytes());
            spec.push(b':');
            spec.extend_from_slice(b.as_bytes());
            fetch = fetch.arg_bytes(&spec);
        }
        None => {
            fetch = fetch.args(["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"]);
        }
    }
    fetch
        .timeout(std::time::Duration::from_secs(3600))
        .run()
        .await?;
    pack_refs(runner, &tmp).await?;
    durable::sync_repo(&tmp).await;
    if final_path.exists() {
        tokio::fs::rename(&final_path, &old).await?;
    } else if let Some(p) = final_path.parent() {
        tokio::fs::create_dir_all(p).await?;
    }
    tokio::fs::rename(&tmp, &final_path).await?;
    durable::sync_name(&final_path).await;
    if old.exists() {
        tokio::fs::remove_dir_all(&old).await?;
    }
    Ok(final_path)
}

/// Moves every ref into one file, which Git syncs, after a command with
/// [`REFS_LATER`].
pub(crate) async fn pack_refs(runner: &Runner, git_dir: &Path) -> Result<(), GitError> {
    runner
        .repo(git_dir)
        .args(["pack-refs", "--all"])
        .timeout(std::time::Duration::from_secs(3600))
        .run()
        .await?;
    Ok(())
}

/// True if the repository has no branches or tags yet.
pub async fn is_empty(runner: &Runner, git_dir: &Path) -> Result<bool, GitError> {
    let out = runner
        .repo(git_dir)
        .args([
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "refs/heads",
            "refs/tags",
        ])
        .run()
        .await?;
    Ok(out.stdout.is_empty())
}

/// Points `HEAD` at `full_ref` (e.g. `refs/heads/main`) after validating it.
pub async fn set_head(runner: &Runner, git_dir: &Path, full_ref: &str) -> Result<(), GitError> {
    let r = RefName::parse(full_ref.as_bytes().to_vec()).map_err(GitError::InvalidArgument)?;
    runner
        .repo(git_dir)
        .args(["symbolic-ref", "HEAD"])
        .arg_bytes(r.as_bytes())
        .run()
        .await?;
    durable::sync_head(git_dir).await;
    Ok(())
}

/// Pushes and repository maintenance never overlap. `git gc` removes the
/// loose objects it packed and then their empty `objects/xx` directories;
/// a push moving its quarantined objects into such a directory at that
/// moment fails ("unable to migrate objects to permanent storage"). Pushes
/// share a lock for as long as `receive-pack` runs; maintenance takes it
/// alone. Maintenance first closes a gate that new pushes pass on their way
/// to the lock, so a steady stream of pushes can't starve it: they wait
/// until it's done. These are file locks in the repository, so they hold
/// between processes too.
const PUSH_LOCK: &str = "slath-push.lock";
const GATE: &str = "slath-push-gate.lock";

/// A push's share of a repository's lock; released when dropped.
#[derive(Debug)]
pub struct PushLock {
    _lock: std::fs::File,
}

/// Maintenance's hold on a repository; released when dropped.
#[derive(Debug)]
pub struct MaintenanceLock {
    _gate: std::fs::File,
    _lock: std::fs::File,
}

fn lock_file(git_dir: &Path, name: &str) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(git_dir.join(name))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, GitError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| GitError::Io(std::io::Error::other(e.to_string())))?
        .map_err(GitError::Io)
}

/// Takes a push's share of the repository's lock, waiting while
/// maintenance runs.
pub async fn push_lock(git_dir: &Path) -> Result<PushLock, GitError> {
    let dir = git_dir.to_owned();
    blocking(move || {
        let gate = lock_file(&dir, GATE)?;
        gate.lock_shared()?;
        let lock = lock_file(&dir, PUSH_LOCK)?;
        lock.lock_shared()?;
        Ok(PushLock { _lock: lock })
    })
    .await
}

/// Takes the repository's lock for maintenance: closes the gate to new
/// pushes, then waits up to `wait` for the running ones to finish. `None`
/// if they didn't; the gate opens again.
pub async fn maintenance_lock(
    git_dir: &Path,
    wait: std::time::Duration,
) -> Result<Option<MaintenanceLock>, GitError> {
    let dir = git_dir.to_owned();
    blocking(move || {
        let gate = lock_file(&dir, GATE)?;
        gate.lock()?;
        let lock = lock_file(&dir, PUSH_LOCK)?;
        let until = std::time::Instant::now() + wait;
        loop {
            match lock.try_lock() {
                Ok(()) => {
                    return Ok(Some(MaintenanceLock {
                        _gate: gate,
                        _lock: lock,
                    }));
                }
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
    })
    .await
}

/// What a maintenance run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maintained {
    /// `git maintenance is-needed` said there was nothing to do; the push
    /// lock wasn't taken.
    NotNeeded,
    /// Pushes kept running for longer than the wait; nothing was done.
    Busy,
    /// The geometric run.
    Ran,
    /// The full repack.
    Deep,
}

/// The tasks of a regular run.
const TASKS: [&str; 4] = [
    "--task=geometric-repack",
    "--task=commit-graph",
    "--task=pack-refs",
    "--task=reflog-expire",
];

/// Git's settings for maintenance: bitmaps with the multi-pack index,
/// changed-path Bloom filters (version 2) in the commit-graph, and
/// unreachable objects kept for two weeks. The thresholds suit a server
/// rather than Git's client defaults: a repack once 100 loose objects
/// wait (Git: 6700), and the commit-graph for every new commit (Git:
/// 100), so path-limited history always has its Bloom filters.
fn maintenance_config(cmd: crate::runner::Invocation) -> crate::runner::Invocation {
    cmd.config("maintenance.geometric-repack.auto", "100")
        .config("maintenance.commit-graph.auto", "1")
        .config("repack.writeBitmaps", "true")
        .config("commitGraph.changedPaths", "true")
        .config("commitGraph.changedPathsVersion", "2")
        .config("gc.pruneExpire", "2.weeks.ago")
}

/// Maintains a repository for serving: with `deep`, a full repack with
/// path-walk packing and cruft packs; otherwise the geometric strategy,
/// only where `git maintenance is-needed` says so. Both keep a multi-pack
/// index with a bitmap and a split commit-graph. Objects reachable from
/// any ref, including Slath's internal `refs/slath/*`, are kept;
/// unreachable ones only for two weeks.
///
/// Runs only while no push does (see [`push_lock`]): [`Maintained::Busy`]
/// when pushes kept running for longer than `wait`.
pub async fn maintain(
    runner: &Runner,
    git_dir: &Path,
    deep: bool,
    timeout: std::time::Duration,
    wait: std::time::Duration,
) -> Result<Maintained, GitError> {
    if !deep {
        let needed = maintenance_config(runner.repo(git_dir))
            .args(["maintenance", "is-needed", "--auto"])
            .args(TASKS)
            .timeout(timeout)
            .output()
            .await?
            .status
            .success();
        if !needed {
            return Ok(Maintained::NotNeeded);
        }
    }
    let Some(_lock) = maintenance_lock(git_dir, wait).await? else {
        return Ok(Maintained::Busy);
    };
    let started = std::time::Instant::now();
    if deep {
        maintenance_config(runner.repo(git_dir))
            .args([
                "repack",
                "-a",
                "-d",
                "-f",
                "-q",
                "--cruft",
                "--cruft-expiration=2.weeks.ago",
                "--path-walk",
                "--write-midx",
                "--write-bitmap-index",
            ])
            .timeout(timeout)
            .run()
            .await?;
        // The repack expires packed objects; loose ones that nothing
        // reaches go here, as `git gc` does.
        runner
            .repo(git_dir)
            .args(["prune", "--expire=2.weeks.ago"])
            .timeout(timeout.saturating_sub(started.elapsed()))
            .run()
            .await?;
    }
    let rest = timeout.saturating_sub(started.elapsed());
    let mut run = maintenance_config(runner.repo(git_dir)).args(["maintenance", "run", "--quiet"]);
    // Each task is incremental, so once `is-needed` says there is work
    // they all run: Git's `--auto` estimates loose objects from one of
    // 256 directories, which misses the few hundred a server collects
    // between runs. After a full repack, only the other tasks.
    run = if deep {
        run.args(&TASKS[1..])
    } else {
        run.args(TASKS)
    };
    run.timeout(rest).run().await?;
    Ok(if deep {
        Maintained::Deep
    } else {
        Maintained::Ran
    })
}

/// What a repository's object store looks like, for operators.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Health {
    pub packs: u64,
    pub loose_objects: u64,
    /// Bytes of cruft packs (unreachable objects waiting to expire).
    pub cruft_bytes: u64,
    pub refs: u64,
    /// The multi-pack index has a bitmap.
    pub bitmap: bool,
    /// Seconds since the commit-graph was written; `None` without one.
    pub commit_graph_age_s: Option<u64>,
    /// Seconds since the bitmap was written; `None` without one.
    pub bitmap_age_s: Option<u64>,
}

/// Seconds since `path` was modified, if it exists.
fn age(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.elapsed().map_or(0, |d| d.as_secs()))
}

/// The files of the object store that [`Health`] reads: cruft bytes,
/// bitmap, bitmap age, commit-graph age.
fn store_files(objects: &Path) -> (u64, bool, Option<u64>, Option<u64>) {
    let pack = objects.join("pack");
    let mut cruft = 0;
    let mut bitmap_age: Option<u64> = None;
    let mut midx_bitmap = false;
    if let Ok(entries) = std::fs::read_dir(&pack) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.extension().is_some_and(|e| e == "mtimes") {
                cruft += std::fs::metadata(path.with_extension("pack")).map_or(0, |m| m.len());
            } else if name.starts_with("multi-pack-index-") && name.ends_with(".bitmap") {
                midx_bitmap = true;
                bitmap_age = age(&path);
            }
        }
    }
    let graph = [
        objects.join("info/commit-graphs/commit-graph-chain"),
        objects.join("info/commit-graph"),
    ]
    .iter()
    .find_map(|p| age(p));
    (cruft, midx_bitmap, bitmap_age, graph)
}

/// Measures a repository's object store.
pub async fn health(runner: &Runner, git_dir: &Path) -> Result<Health, GitError> {
    let counted = runner
        .repo(git_dir)
        .args(["count-objects", "-v"])
        .run()
        .await?;
    let text = String::from_utf8_lossy(&counted.stdout);
    let value = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once(": "))
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let refs = runner
        .repo(git_dir)
        .args(["for-each-ref", "--format=."])
        .run()
        .await?
        .stdout
        .iter()
        .filter(|b| **b == b'.')
        .count();
    let objects = git_dir.join("objects");
    let (cruft_bytes, bitmap, bitmap_age_s, commit_graph_age_s) =
        blocking(move || Ok(store_files(&objects))).await?;
    Ok(Health {
        packs: value("packs"),
        loose_objects: value("count"),
        cruft_bytes,
        refs: u64::try_from(refs).unwrap_or(u64::MAX),
        bitmap,
        commit_graph_age_s,
        bitmap_age_s,
    })
}

/// Bytes on disk used by objects (`git count-objects -v`: loose, packed,
/// and garbage).
pub async fn disk_usage(runner: &Runner, git_dir: &Path) -> Result<u64, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["count-objects", "-v"])
        .run()
        .await?;
    Ok(parse_count_objects(&out.stdout))
}

fn parse_count_objects(out: &[u8]) -> u64 {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|l| l.split_once(": "))
        .filter(|(k, _)| matches!(*k, "size" | "size-pack" | "size-garbage"))
        .filter_map(|(_, v)| v.trim().parse::<u64>().ok())
        .sum::<u64>()
        .saturating_mul(1024)
}

/// Checks that every object reachable from the refs is present
/// (`git fsck --connectivity-only`).
pub async fn check_connectivity(runner: &Runner, git_dir: &Path) -> Result<(), GitError> {
    runner
        .repo(git_dir)
        .args([
            "fsck",
            "--connectivity-only",
            "--no-dangling",
            "--no-progress",
        ])
        .run()
        .await?;
    Ok(())
}

/// True if commit `old` is an ancestor of `new` (a fast-forward), with the
/// objects of a quarantined push when `quarantine` is given.
pub async fn is_ancestor(
    runner: &Runner,
    git_dir: &Path,
    old: &crate::object::ObjectId,
    new: &crate::object::ObjectId,
    quarantine: Option<&Path>,
) -> Result<bool, GitError> {
    let mut inv = runner.repo(git_dir);
    if let Some(q) = quarantine {
        inv = inv.quarantine(git_dir, q)?;
    }
    let out = inv
        .args(["merge-base", "--is-ancestor", "--end-of-options"])
        .arg(old.as_str())
        .arg(new.as_str())
        .output()
        .await?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(GitError::Failed {
            status: out.status,
            stderr: out.stderr,
        }),
    }
}

/// Of more objects than this with the same beginning, none is looked at.
const MAX_SAME_BEGINNING: usize = 1000;

/// The full ID of the commit an abbreviated (or full) hex ID names, if
/// exactly one commit matches. Git isn't asked for `<prefix>^{commit}`,
/// since it would prefer a branch or tag of that name.
pub async fn resolve_commit_prefix(
    runner: &Runner,
    git_dir: &Path,
    prefix: &str,
) -> Result<Option<String>, GitError> {
    if !(4..=40).contains(&prefix.len()) || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let out = runner
        .repo(git_dir)
        .arg("rev-parse")
        .arg(format!("--disambiguate={}", prefix.to_ascii_lowercase()))
        .run()
        .await?;
    let ids: Vec<&[u8]> = out.stdout.split(|&b| b == b'\n').collect();
    let ids: Vec<&[u8]> = ids.into_iter().filter(|id| !id.is_empty()).collect();
    if ids.is_empty() || ids.len() > MAX_SAME_BEGINNING {
        return Ok(None);
    }
    let mut reader = ObjectReader::open(runner, git_dir).await?;
    let mut found = None;
    for id in ids {
        let id = ObjectId::parse(id).map_err(GitError::Protocol)?;
        if let Some((ObjectType::Commit, _)) = reader.info(&id).await?
            && found.replace(id).is_some()
        {
            return Ok(None);
        }
    }
    Ok(found.map(|id| id.as_str().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_objects_sizes_are_summed_in_bytes() {
        let out = b"count: 3\nsize: 12\nin-pack: 40\npacks: 1\nsize-pack: 100\nprune-packable: 0\ngarbage: 0\nsize-garbage: 2\n";
        assert_eq!(parse_count_objects(out), 114 * 1024);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pushes_and_maintenance_never_overlap() {
        use std::time::Duration;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        // Pushes share the lock; maintenance waits for them and gives up.
        let a = push_lock(dir).await.unwrap();
        let b = push_lock(dir).await.unwrap();
        let m = maintenance_lock(dir, Duration::from_millis(100)).await;
        assert!(m.unwrap().is_none());
        // Its gate opened again: another push gets through.
        let c = push_lock(dir).await.unwrap();
        drop((a, b, c));
        let m = maintenance_lock(dir, Duration::from_millis(100))
            .await
            .unwrap()
            .expect("no push runs");
        // While maintenance runs, a push waits until it's done.
        let waiting = tokio::spawn({
            let dir = dir.to_owned();
            async move { push_lock(&dir).await.unwrap() }
        });
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!waiting.is_finished());
        drop(m);
        let p = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
        drop(p);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_maintenance_holds_new_pushes_back() {
        use std::time::Duration;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_owned();
        let running = push_lock(&dir).await.unwrap();
        let maintenance = tokio::spawn({
            let dir = dir.clone();
            async move {
                maintenance_lock(&dir, Duration::from_secs(5))
                    .await
                    .unwrap()
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        // A push that arrives now waits behind maintenance, so a stream of
        // pushes can't keep it out.
        let late = tokio::spawn({
            let dir = dir.clone();
            async move { push_lock(&dir).await.unwrap() }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!late.is_finished());
        drop(running);
        let m = maintenance.await.unwrap().expect("the running push ended");
        assert!(!late.is_finished());
        drop(m);
        drop(late.await.unwrap());
    }

    #[test]
    fn paths_derive_from_ids_only() {
        let id: RepoId = "0192f1a2-3b4c-7d5e-8f60-718293a4b5c6".parse().unwrap();
        assert_eq!(
            repo_path(Path::new("/data"), id),
            Path::new("/data/repos/01/0192f1a2-3b4c-7d5e-8f60-718293a4b5c6.git")
        );
    }
}
