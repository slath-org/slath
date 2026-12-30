// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only operations for the code browser: refs, ref resolution, trees,
//! blobs, history, and diffs. User input only reaches Git as validated
//! full ref names or object IDs after `--end-of-options`, and as paths
//! after `--`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::args::{MAX_REF_LEN, RefName, RepoPath};
use crate::error::GitError;
use crate::object::{Blob, EntryKind, ObjectId, ObjectReader, TreeEntry};
use crate::runner::{Runner, Texts};

/// The ID of the empty tree (base for a root commit's diff).
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Tag,
    Commit,
}

/// A branch or tag with its commit.
#[derive(Debug, Clone)]
pub struct RefInfo {
    /// Short name (without `refs/heads/` or `refs/tags/`); may be non-UTF-8.
    pub name: Vec<u8>,
    pub commit: ObjectId,
    /// Unix time of the commit (branches) or tag.
    pub time: i64,
    pub subject: String,
}

/// The fields of a commit in [`LOG_FORMAT`]: author name, address, and
/// subject are texts.
const LOG_TEXTS: Texts = Texts {
    ends: b"\0",
    is_text: |i, _| matches!(i % 6, 2 | 3 | 5),
};
const LOG_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s";

/// Parents of a commit that pages and lists show. Git doesn't limit them, and takes
/// the same one many times.
pub const MAX_PARENTS: usize = 1000;

/// Lists branches or tags, newest first, at most `limit`. Branches under
/// `hide` (a branch name prefix the caller validated, or empty for none)
/// are left out, like fork merge request branches always are.
pub async fn list_refs(
    runner: &Runner,
    git_dir: &Path,
    kind: RefKind,
    limit: usize,
    hide: &str,
) -> Result<Vec<RefInfo>, GitError> {
    let prefix = match kind {
        RefKind::Branch => "refs/heads/",
        RefKind::Tag => "refs/tags/",
        RefKind::Commit => return Ok(Vec::new()),
    };
    let mut args = vec![
        "for-each-ref".to_owned(),
        "--sort=-creatordate".to_owned(),
        format!("--count={limit}"),
        "--format=%(objectname)%00%(*objectname)%00%(refname)%00%(creatordate:unix)%00%(contents:subject)".to_owned(),
        // Fork merge request branches aren't the repository's own.
        "--exclude=refs/heads/mr/".to_owned(),
    ];
    if kind == RefKind::Branch && !hide.is_empty() {
        // `*` stops at a slash, so names with more levels need `*/**`.
        // The prefix has no glob characters (the caller checked it).
        args.push(format!("--exclude=refs/heads/{hide}*"));
        args.push(format!("--exclude=refs/heads/{hide}*/**"));
    }
    args.push(prefix.to_owned());
    let out = runner
        .repo(git_dir)
        .args(args)
        .cut_texts(Texts {
            ends: b"\0\n",
            is_text: |i, _| i % 5 == 4,
        })
        .run()
        .await?;
    let mut refs = Vec::new();
    for line in out.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let f: Vec<&[u8]> = line.splitn(5, |&b| b == 0).collect();
        if f.len() < 5 {
            continue;
        }
        let target = if f[1].is_empty() { f[0] } else { f[1] };
        let Ok(commit) = ObjectId::parse(target) else {
            continue;
        };
        refs.push(RefInfo {
            name: f[2]
                .strip_prefix(prefix.as_bytes())
                .unwrap_or(f[2])
                .to_vec(),
            commit,
            time: std::str::from_utf8(f[3])
                .ok()
                .and_then(|t| t.parse().ok())
                .unwrap_or(0),
            subject: String::from_utf8_lossy(f[4]).into_owned(),
        });
    }
    Ok(refs)
}

/// What a tag points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTarget {
    /// An object of its own if it's annotated.
    pub object: ObjectId,
    pub commit: ObjectId,
}

/// The tag with exactly this full name, if it leads to a commit.
pub async fn find_tag(
    runner: &Runner,
    git_dir: &Path,
    name: &RefName,
) -> Result<Option<TagTarget>, GitError> {
    let format = "%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)";
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", &format!("--format={format}")])
        .arg_bytes(name.as_bytes())
        .run()
        .await?;
    // It also lists what's below the name, as below a folder.
    let tag = out.stdout.split(|&b| b == b'\n').find_map(|line| {
        let fields: Vec<&[u8]> = line.split(|&b| b == 0).collect();
        let &[found, object, kind, peeled, peeled_kind] = fields.as_slice() else {
            return None;
        };
        let commit = match (kind, peeled_kind) {
            (b"commit", _) => object,
            (_, b"commit") => peeled,
            _ => return None,
        };
        (found == name.as_bytes()).then_some((object, commit))
    });
    Ok(tag.and_then(|(object, commit)| {
        Some(TagTarget {
            object: ObjectId::parse(object).ok()?,
            commit: ObjectId::parse(commit).ok()?,
        })
    }))
}

/// The commit a full ref (or object ID) points to, or `None`.
pub async fn resolve_commit(
    runner: &Runner,
    git_dir: &Path,
    rev: &[u8],
) -> Result<Option<ObjectId>, GitError> {
    let mut arg = rev.to_vec();
    arg.extend_from_slice(b"^{commit}");
    let out = runner
        .repo(git_dir)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg_bytes(&arg)
        .output()
        .await?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(ObjectId::parse(out.stdout.trim_ascii()).ok())
}

/// The branches and tags (full names) whose history contains `oid`, at
/// most `max`.
pub async fn refs_containing(
    runner: &Runner,
    git_dir: &Path,
    oid: &ObjectId,
    max: usize,
) -> Result<Vec<Vec<u8>>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", "--format=%(refname)", "--contains"])
        .arg(oid.as_str())
        .args(["refs/heads/", "refs/tags/"])
        .run()
        .await?;
    Ok(out
        .stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .take(max)
        .map(<[u8]>::to_vec)
        .collect())
}

/// Whether a commit belongs to a branch or a tag. Git gives anybody who can
/// read a repository any commit in it by its hash, also one that was only
/// proposed in a merge request.
pub async fn is_on_branch_or_tag(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
) -> Result<bool, GitError> {
    // Merge requests are there as branches, too.
    let proposed = String::from_utf8_lossy(crate::refs::MR_BRANCH_PREFIX);
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", "--count=1", "--format=%(refname)"])
        .arg(format!("--exclude={proposed}"))
        .args(["--contains", commit.as_str()])
        .args(["refs/heads/", "refs/tags/"])
        .output()
        .await?;
    match out.status.code() {
        Some(0) => Ok(!out.stdout.is_empty()),
        // There's no such commit.
        Some(129) => Ok(false),
        _ => Err(GitError::Failed {
            status: out.status,
            stderr: out.stderr,
        }),
    }
}

/// A `ref/path` from a URL, resolved.
#[derive(Debug, Clone)]
pub struct RefPath {
    pub kind: RefKind,
    /// The short ref name (or the object ID).
    pub name: Vec<u8>,
    pub commit: ObjectId,
    pub path: RepoPath,
}

/// Resolves `<ref>/<path>` by a full commit ID, then the longest existing
/// branch, then tag. Short names never reach Git: candidates are matched
/// against the listed refs first and then resolved as full ref names.
pub async fn resolve_ref_path(
    runner: &Runner,
    git_dir: &Path,
    ref_and_path: &[u8],
) -> Result<Option<RefPath>, GitError> {
    let segments: Vec<&[u8]> = ref_and_path.split(|&b| b == b'/').collect();
    if segments.is_empty() || segments[0].is_empty() {
        return Ok(None);
    }
    // An ID always means its commit: a link by ID mustn't show something
    // else because somebody gave a branch that name.
    if let Ok(oid) = ObjectId::parse(segments[0])
        && let Some(commit) = resolve_commit(runner, git_dir, oid.as_str().as_bytes()).await?
    {
        let path = RepoPath::parse(segments[1..].join(&b'/')).map_err(GitError::InvalidArgument)?;
        return Ok(Some(RefPath {
            kind: RefKind::Commit,
            name: oid.as_str().as_bytes().to_vec(),
            commit,
            path,
        }));
    }
    // Only these are asked for: a repository can have very many refs.
    let candidates = ref_candidates(&segments);
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut patterns = Vec::new();
    for (_, _, name) in &candidates {
        patterns.extend_from_slice(name.as_bytes());
        patterns.push(b'\n');
    }
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", "--format=%(refname)", "--stdin"])
        .stdin(patterns)
        .run()
        .await?;
    // A pattern also matches what's below it, as in a directory.
    let names: HashSet<&[u8]> = out.stdout.split(|&b| b == b'\n').collect();
    for (kind, len, full) in candidates {
        if !names.contains(full.as_bytes()) {
            continue;
        }
        let Some(commit) = resolve_commit(runner, git_dir, full.as_bytes()).await? else {
            return Ok(None);
        };
        let path =
            RepoPath::parse(segments[len..].join(&b'/')).map_err(GitError::InvalidArgument)?;
        return Ok(Some(RefPath {
            kind,
            name: segments[..len].join(&b'/'),
            commit,
            path,
        }));
    }
    Ok(None)
}

/// The refs that the first parts of `<ref>/<path>` can name, in the order
/// in which they count, with how many parts each takes.
fn ref_candidates(segments: &[&[u8]]) -> Vec<(RefKind, usize, RefName)> {
    let mut found = Vec::new();
    for (kind, prefix) in [
        (RefKind::Branch, &b"refs/heads/"[..]),
        (RefKind::Tag, &b"refs/tags/"[..]),
    ] {
        // Longer than any ref's name, no more parts are of use.
        let mut length = 0;
        let short_enough = segments.iter().take_while(|s| {
            length += s.len() + 1;
            length <= MAX_REF_LEN
        });
        for len in (1..=short_enough.count()).rev() {
            let short = segments[..len].join(&b'/');
            if let Ok(name) = RefName::parse([prefix, &short].concat()) {
                found.push((kind, len, name));
            }
        }
    }
    found
}

/// What a path in a commit's tree is.
#[derive(Debug, Clone)]
pub enum PathObject {
    Tree(Vec<TreeEntry>),
    Blob { entry: TreeEntry },
}

/// The files directly in a directory of a commit, by path. Links aren't
/// among them: they could name a file anywhere.
pub async fn files_in(
    reader: &mut ObjectReader,
    commit: &ObjectId,
    directory: &str,
) -> Result<Vec<(String, ObjectId)>, GitError> {
    let path = RepoPath::parse(directory).map_err(GitError::InvalidArgument)?;
    let Some(PathObject::Tree(entries)) = lookup_path(reader, commit, &path).await? else {
        return Ok(Vec::new());
    };
    let is_file = |kind| matches!(kind, EntryKind::File | EntryKind::Executable);
    let files = entries.into_iter().filter(|entry| is_file(entry.kind()));
    let named = files.filter_map(|entry| {
        let name = std::str::from_utf8(&entry.name).ok()?;
        Some((format!("{directory}/{name}"), entry.oid.clone()))
    });
    Ok(named.collect())
}

/// Walks `path` from the commit's root tree.
pub async fn lookup_path(
    reader: &mut ObjectReader,
    commit: &ObjectId,
    path: &RepoPath,
) -> Result<Option<PathObject>, GitError> {
    let raw = reader.read_raw_commit(commit).await?;
    let tree = raw
        .tree()
        .ok_or(GitError::Protocol("commit without tree"))?;
    let mut tree_oid = ObjectId::parse(tree).map_err(GitError::Protocol)?;
    if path.is_root() {
        return Ok(Some(PathObject::Tree(sorted(
            reader.read_tree(&tree_oid).await?,
        ))));
    }
    let parts: Vec<&[u8]> = path
        .as_bytes()
        .split(|&b| b == b'/')
        .filter(|p| !p.is_empty())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let entries = reader.read_tree(&tree_oid).await?;
        let Some(e) = entries.into_iter().find(|e| e.name.as_slice() == *part) else {
            return Ok(None);
        };
        let last = i + 1 == parts.len();
        match e.kind() {
            crate::object::EntryKind::Tree => {
                tree_oid = e.oid.clone();
                if last {
                    return Ok(Some(PathObject::Tree(sorted(
                        reader.read_tree(&tree_oid).await?,
                    ))));
                }
            }
            // Symlinks and submodules are never followed.
            _ if last => return Ok(Some(PathObject::Blob { entry: e })),
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Directories first, then files, by name.
fn sorted(mut entries: Vec<TreeEntry>) -> Vec<TreeEntry> {
    entries.sort_by(|a, b| {
        let da = a.kind() == crate::object::EntryKind::Tree;
        let db = b.kind() == crate::object::EntryKind::Tree;
        db.cmp(&da).then_with(|| a.name.cmp(&b.name))
    });
    entries
}

/// Reads a blob if it's at most `limit` bytes.
pub async fn read_blob(
    reader: &mut ObjectReader,
    oid: &ObjectId,
    limit: usize,
) -> Result<Blob, GitError> {
    reader.read_blob(oid, limit).await
}

/// One commit in a history listing.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub oid: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author_name: String,
    pub author_email: String,
    pub author_time: i64,
    pub subject: String,
}

/// History from `commit` (optionally limited to `path`), `skip`/`max` for paging.
pub async fn log(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    path: &RepoPath,
    skip: usize,
    max: usize,
) -> Result<Vec<LogEntry>, GitError> {
    let mut inv = runner.repo(git_dir).args([
        "log",
        "--no-color",
        "-z",
        LOG_FORMAT,
        &format!("--skip={skip}"),
        &format!("--max-count={max}"),
        "--end-of-options",
        commit.as_str(),
        "--",
    ]);
    if !path.is_root() {
        inv = inv.arg_bytes(&path.pathspec());
    }
    let out = inv.cut_texts(LOG_TEXTS).run().await?;
    Ok(parse_log(&out.stdout))
}

fn parse_log(stdout: &[u8]) -> Vec<LogEntry> {
    let fields: Vec<&[u8]> = stdout.split(|&b| b == 0).collect();
    let mut entries = Vec::new();
    for chunk in fields.chunks(6) {
        if chunk.len() < 6 {
            break;
        }
        let Ok(oid) = ObjectId::parse(chunk[0].trim_ascii()) else {
            continue;
        };
        entries.push(LogEntry {
            oid,
            parents: chunk[1]
                .split(|&b| b == b' ')
                .filter_map(|p| ObjectId::parse(p).ok())
                .take(MAX_PARENTS)
                .collect(),
            author_name: String::from_utf8_lossy(chunk[2]).into_owned(),
            author_email: String::from_utf8_lossy(chunk[3]).into_owned(),
            author_time: std::str::from_utf8(chunk[4])
                .ok()
                .and_then(|t| t.parse().ok())
                .unwrap_or(0),
            subject: String::from_utf8_lossy(chunk[5]).into_owned(),
        });
    }
    entries
}

/// The commits reachable from `head` but not from `base` (all of them
/// without a base), oldest first, at most `max` (from the newest).
pub async fn log_range(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    head: &ObjectId,
    max: usize,
) -> Result<Vec<LogEntry>, GitError> {
    let range = match base {
        Some(b) => format!("{}..{}", b.as_str(), head.as_str()),
        None => head.as_str().to_owned(),
    };
    let out = runner
        .repo(git_dir)
        .args([
            "log",
            "--no-color",
            "-z",
            "--topo-order",
            LOG_FORMAT,
            &format!("--max-count={max}"),
            "--end-of-options",
            &range,
            "--",
        ])
        .cut_texts(LOG_TEXTS)
        .run()
        .await?;
    let mut entries = parse_log(&out.stdout);
    entries.reverse();
    Ok(entries)
}

/// The commits reachable from `tips` but neither from `known` nor from any
/// branch or tag apart from the branches named in `except` (short names,
/// without `refs/heads/`), newest first, at most `max`. After a push that
/// moved `except` from `known` to `tips`, these are the commits the push
/// brought: commits another branch or tag already had (say, ones the
/// server rewrote on a merge request branch) aren't. Internal refs outside
/// branches and tags don't count.
pub async fn new_commits(
    runner: &Runner,
    git_dir: &Path,
    tips: &[ObjectId],
    known: &[ObjectId],
    except: &[&[u8]],
    max: usize,
) -> Result<Vec<ObjectId>, GitError> {
    if tips.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "rev-list".to_owned(),
        "--topo-order".to_owned(),
        format!("--max-count={max}"),
    ];
    args.extend(tips.iter().map(|t| t.as_str().to_owned()));
    args.push("--not".to_owned());
    args.extend(known.iter().map(|k| k.as_str().to_owned()));
    // Branch names can't hold glob characters, so each pattern matches
    // exactly one branch.
    for name in except {
        args.push(format!("--exclude={}", String::from_utf8_lossy(name)));
    }
    args.extend(["--branches".to_owned(), "--tags".to_owned()]);
    let out = runner.repo(git_dir).args(args).run().await?;
    out.stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| ObjectId::parse(l).map_err(GitError::Protocol))
        .collect()
}

/// The full messages of the commits reachable from `head` but not from
/// `base` (all of them without a base), oldest first, at most `max` (from
/// the newest).
pub async fn messages_range(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    head: &ObjectId,
    max: usize,
) -> Result<Vec<(ObjectId, String)>, GitError> {
    let range = match base {
        Some(b) => format!("{}..{}", b.as_str(), head.as_str()),
        None => head.as_str().to_owned(),
    };
    let out = runner
        .repo(git_dir)
        .args([
            "log",
            "--no-color",
            "-z",
            "--topo-order",
            "--format=%H%x00%B",
            &format!("--max-count={max}"),
            "--end-of-options",
            &range,
            "--",
        ])
        .run()
        .await?;
    let fields: Vec<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    let mut entries: Vec<(ObjectId, String)> = fields
        .chunks(2)
        .filter(|c| c.len() == 2)
        .filter_map(|c| {
            let oid = ObjectId::parse(c[0].trim_ascii()).ok()?;
            Some((oid, String::from_utf8_lossy(c[1]).into_owned()))
        })
        .collect();
    entries.reverse();
    Ok(entries)
}

/// The best common ancestor of two commits, if they have one.
pub async fn merge_base(
    runner: &Runner,
    git_dir: &Path,
    a: &ObjectId,
    b: &ObjectId,
) -> Result<Option<ObjectId>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["merge-base", "--end-of-options", a.as_str(), b.as_str()])
        .output()
        .await?;
    match out.status.code() {
        Some(0) => ObjectId::parse(out.stdout.trim_ascii())
            .map(Some)
            .map_err(GitError::Protocol),
        Some(1) => Ok(None),
        _ => Err(GitError::Failed {
            status: out.status,
            stderr: out.stderr,
        }),
    }
}

/// How a diff is computed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffOptions {
    /// `--ignore-all-space`.
    pub ignore_whitespace: bool,
}

/// The unified diff from `base` (or the empty tree) to `commit`, and
/// whether it was cut at `max_bytes` (then empty).
pub async fn commit_diff(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), GitError> {
    diff(
        runner,
        git_dir,
        base,
        commit,
        DiffOptions::default(),
        max_bytes,
    )
    .await
}

/// Like [`commit_diff`], with options.
pub async fn diff(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
    opts: DiffOptions,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), GitError> {
    let base = base.map_or(EMPTY_TREE, ObjectId::as_str);
    let mut cmd = runner
        .repo(git_dir)
        .config("core.quotePath", "false")
        .diff_attributes()
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "--full-index",
            "--patch",
        ]);
    if opts.ignore_whitespace {
        cmd = cmd.arg("--ignore-all-space");
    }
    let result = cmd
        .args(["--end-of-options", base, commit.as_str()])
        .max_output(max_bytes)
        .run()
        .await;
    match result {
        Ok(out) => Ok((out.stdout, false)),
        Err(GitError::Limit(crate::LimitKind::Output)) => Ok((Vec::new(), true)),
        Err(e) => Err(e),
    }
}

/// The commits from `base` (exclusive) to `head` as `git format-patch`
/// mails, oldest first; without a base, just `head` (its whole tree for a
/// root commit). The flag says the output exceeded `max_bytes` (nothing is
/// returned then).
pub async fn format_patch(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    head: &ObjectId,
    root: bool,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), GitError> {
    let mut cmd = runner
        .repo(git_dir)
        .config("core.quotePath", "false")
        .diff_attributes()
        .args([
            "format-patch",
            "--stdout",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-signature",
            "-M",
            "--full-index",
        ]);
    let range = match base {
        Some(b) => format!("{}..{}", b.as_str(), head.as_str()),
        None => {
            cmd = cmd.arg("-1");
            if root {
                cmd = cmd.arg("--root");
            }
            head.as_str().to_owned()
        }
    };
    let result = cmd
        .args(["--end-of-options", &range, "--"])
        .max_output(max_bytes)
        .run()
        .await;
    match result {
        Ok(out) => Ok((out.stdout, false)),
        Err(GitError::Limit(crate::LimitKind::Output)) => Ok((Vec::new(), true)),
        Err(e) => Err(e),
    }
}

/// One commit's author and the size of its own patch (against its first
/// parent, renames detected as in [`diff`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitStat {
    pub oid: ObjectId,
    pub author_name: String,
    pub author_email: String,
    pub author_time: i64,
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

/// [`CommitStat`] of each commit in `commits`, in one Git call; unknown
/// commits fail the call. A merge commit counts as changing nothing.
pub async fn commit_stats(
    runner: &Runner,
    git_dir: &Path,
    commits: &[ObjectId],
) -> Result<Vec<CommitStat>, GitError> {
    if commits.is_empty() {
        return Ok(Vec::new());
    }
    let mut cmd = runner.repo(git_dir).args([
        "log",
        "--no-color",
        "--no-walk=unsorted",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "--shortstat",
        "--format=%H%x00%an%x00%ae%x00%at%x00",
        "--end-of-options",
    ]);
    for c in commits {
        cmd = cmd.arg(c.as_str());
    }
    let out = cmd
        .arg("--")
        .cut_texts(Texts {
            ends: b"\0",
            is_text: |i, _| matches!(i % 4, 1 | 2),
        })
        .run()
        .await?;
    Ok(parse_stats(&out.stdout))
}

/// Parses `commit_stats` output: per commit its ID, author name, email,
/// and time, each ended by NUL, then the shortstat line (none for an
/// empty patch) ended by a newline, right before the next commit's ID.
fn parse_stats(stdout: &[u8]) -> Vec<CommitStat> {
    let fields: Vec<&[u8]> = stdout.split(|&b| b == 0).collect();
    let mut out = Vec::new();
    let mut i = 0;
    // The first ID has nothing before it.
    let mut lead: &[u8] = fields.first().copied().unwrap_or_default();
    while i + 4 < fields.len() {
        // `lead` is the shortstat of the previous commit, then this ID.
        let start = lead.iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1);
        let Ok(oid) = ObjectId::parse(lead[start..].trim_ascii()) else {
            break;
        };
        if let Some(last) = out.last_mut() {
            apply_shortstat(last, &lead[..start]);
        }
        out.push(CommitStat {
            oid,
            author_name: String::from_utf8_lossy(fields[i + 1]).into_owned(),
            author_email: String::from_utf8_lossy(fields[i + 2]).into_owned(),
            author_time: std::str::from_utf8(fields[i + 3])
                .ok()
                .and_then(|t| t.parse().ok())
                .unwrap_or(0),
            files: 0,
            added: 0,
            removed: 0,
        });
        lead = fields[i + 4];
        i += 4;
    }
    if let Some(last) = out.last_mut() {
        apply_shortstat(last, lead);
    }
    out
}

/// Reads " 3 files changed, 10 insertions(+), 2 deletions(-)".
fn apply_shortstat(s: &mut CommitStat, line: &[u8]) {
    (s.files, s.added, s.removed) = parse_shortstat(line);
}

/// Files, insertions, and deletions of a shortstat line.
fn parse_shortstat(line: &[u8]) -> (usize, usize, usize) {
    let mut out = (0, 0, 0);
    for part in String::from_utf8_lossy(line).split(',') {
        let mut words = part.split_whitespace();
        let (Some(n), Some(what)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(n) = n.parse::<usize>() else { continue };
        if what.starts_with("file") {
            out.0 = n;
        } else if what.starts_with("insertion") {
            out.1 = n;
        } else if what.starts_with("deletion") {
            out.2 = n;
        }
    }
    out
}

/// The files, insertions, and deletions of `base..commit` (renames
/// counted once, as in [`diff`]), for when the diff is too big to read.
pub async fn shortstat(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
) -> Result<(usize, usize, usize), GitError> {
    let base = base.map_or(EMPTY_TREE, ObjectId::as_str);
    let out = runner
        .repo(git_dir)
        .diff_attributes()
        .args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "--shortstat",
            "--end-of-options",
            base,
            commit.as_str(),
        ])
        .run()
        .await?;
    Ok(parse_shortstat(&out.stdout))
}

/// How many files `base..commit` changes (renames counted once, as in
/// [`diff`]), for when the diff itself is too big to read.
pub async fn changed_file_count(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
) -> Result<usize, GitError> {
    let base = base.map_or(EMPTY_TREE, ObjectId::as_str);
    let out = runner
        .repo(git_dir)
        .args([
            "diff",
            "--no-ext-diff",
            "-M",
            "--name-only",
            "-z",
            "--end-of-options",
            base,
            commit.as_str(),
        ])
        .run()
        .await?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .count())
}

/// Every path `base..commit` changes; a rename changes its old and its
/// new path.
pub async fn changed_paths(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
) -> Result<Vec<Vec<u8>>, GitError> {
    let base = base.map_or(EMPTY_TREE, ObjectId::as_str);
    let out = runner
        .repo(git_dir)
        .args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            "--end-of-options",
            base,
            commit.as_str(),
        ])
        .run()
        .await?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// A file that `base..commit` changes, as `commit` has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Its new path, or for a deleted file its old one.
    pub path: Vec<u8>,
    /// Its path before, if it was renamed.
    pub renamed_from: Option<Vec<u8>>,
    /// As Git writes it (`100644`), all zeros for a deleted file.
    pub mode: String,
    /// The object, all zeros for a deleted file.
    pub oid: String,
}

impl ChangedFile {
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.mode.bytes().all(|digit| digit == b'0')
    }
}

/// The files `base..commit` changes, renames counted once, as in [`diff`].
pub async fn changed_files(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    commit: &ObjectId,
) -> Result<Vec<ChangedFile>, GitError> {
    let base = base.map_or(EMPTY_TREE, ObjectId::as_str);
    let out = runner
        .repo(git_dir)
        .args([
            "diff",
            "--no-ext-diff",
            "-M",
            "--raw",
            "--no-abbrev",
            "-z",
            "--end-of-options",
            base,
            commit.as_str(),
        ])
        .run()
        .await?;
    Ok(parse_raw(&out.stdout))
}

/// Parses `git diff --raw -z --no-abbrev` output: `:<old mode> <new mode>
/// <old oid> <new oid> <status>` NUL `<path>` NUL, with a second path for
/// renames and copies.
fn parse_raw(out: &[u8]) -> Vec<ChangedFile> {
    let mut fields = out.split(|&b| b == 0);
    let mut files = Vec::new();
    while let Some(meta) = fields.next() {
        let Some(meta) = meta.strip_prefix(b":") else {
            continue;
        };
        let meta = String::from_utf8_lossy(meta);
        let parts: Vec<&str> = meta.split(' ').collect();
        let [_, mode, _, oid, status] = parts[..] else {
            break;
        };
        let Some(mut path) = fields.next() else {
            break;
        };
        let mut renamed_from = None;
        if status.starts_with(['R', 'C']) {
            let Some(new) = fields.next() else {
                break;
            };
            renamed_from = status.starts_with('R').then(|| path.to_vec());
            path = new;
        }
        files.push(ChangedFile {
            path: path.to_vec(),
            renamed_from,
            mode: mode.to_owned(),
            oid: oid.to_owned(),
        });
    }
    files
}

/// Which of `paths` are marked generated in `source`'s `.gitattributes`
/// (`linguist-generated` or `slath-generated` set).
pub async fn generated_paths(
    runner: &Runner,
    git_dir: &Path,
    source: &ObjectId,
    paths: &[Vec<u8>],
) -> Result<std::collections::HashSet<Vec<u8>>, GitError> {
    let mut out = std::collections::HashSet::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let mut input = Vec::new();
    for p in paths {
        input.extend_from_slice(p);
        input.push(0);
    }
    let res = runner
        .repo(git_dir)
        .arg(format!("--attr-source={}", source.as_str()))
        .args([
            "check-attr",
            "-z",
            "--stdin",
            "linguist-generated",
            "slath-generated",
        ])
        .stdin(input)
        .run()
        .await?;
    // NUL-separated triples: path, attribute, value.
    let mut it = res.stdout.split(|b| *b == 0);
    while let (Some(path), Some(_), Some(value)) = (it.next(), it.next(), it.next()) {
        if matches!(value, b"set" | b"true") {
            out.insert(path.to_vec());
        }
    }
    Ok(out)
}

/// `git range-diff` between two commit ranges (`base..head` each), as
/// plain text.
pub async fn range_diff(
    runner: &Runner,
    git_dir: &Path,
    old: (&ObjectId, &ObjectId),
    new: (&ObjectId, &ObjectId),
    creation_factor: u32,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), GitError> {
    let result = runner
        .repo(git_dir)
        .config("core.quotePath", "false")
        .diff_attributes()
        .args([
            "range-diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-notes",
            &format!("--creation-factor={creation_factor}"),
            "--end-of-options",
            &format!("{}..{}", old.0.as_str(), old.1.as_str()),
            &format!("{}..{}", new.0.as_str(), new.1.as_str()),
        ])
        .max_output(max_bytes)
        .run()
        .await;
    match result {
        Ok(out) => Ok((out.stdout, false)),
        Err(GitError::Limit(crate::LimitKind::Output)) => Ok((Vec::new(), true)),
        Err(e) => Err(e),
    }
}

/// One line of `git blame` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// The commit that last changed the line.
    pub commit: ObjectId,
    /// Line number in that commit's version of the file.
    pub orig_line: usize,
    pub text: Vec<u8>,
}

/// What blame shows about a commit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlameCommit {
    pub author_name: String,
    /// The address without its angle brackets.
    pub author_email: String,
    pub author_time: i64,
    pub summary: String,
}

/// Blame of a file: one entry per line, and the commits they come from.
#[derive(Debug, Clone, Default)]
pub struct Blame {
    pub lines: Vec<BlameLine>,
    pub commits: std::collections::HashMap<ObjectId, BlameCommit>,
}

/// Parses `git blame --porcelain` output.
pub fn parse_blame(out: &[u8]) -> Result<Blame, GitError> {
    let bad = || GitError::Protocol("unexpected blame output");
    let mut blame = Blame::default();
    let mut current: Option<(ObjectId, usize)> = None;
    for line in out.split(|&b| b == b'\n') {
        if let Some(text) = line.strip_prefix(b"\t") {
            let (commit, orig) = current.take().ok_or_else(bad)?;
            blame.lines.push(BlameLine {
                commit,
                orig_line: orig,
                text: text.to_vec(),
            });
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if current.is_none() {
            // Header: `<oid> <orig> <final> [<count>]`.
            let mut parts = line.split(|&b| b == b' ');
            let oid = ObjectId::parse(parts.next().ok_or_else(bad)?).map_err(|_| bad())?;
            let orig = parts
                .next()
                .and_then(|p| std::str::from_utf8(p).ok())
                .and_then(|p| p.parse().ok())
                .ok_or_else(bad)?;
            blame.commits.entry(oid.clone()).or_default();
            current = Some((oid, orig));
            continue;
        }
        // Commit information, given once per commit.
        let Some((oid, _)) = &current else { continue };
        let (key, value) = match line.iter().position(|&b| b == b' ') {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &b""[..]),
        };
        let c = blame.commits.entry(oid.clone()).or_default();
        let value = String::from_utf8_lossy(value).into_owned();
        match key {
            b"author" => c.author_name = value,
            b"author-mail" => {
                c.author_email = value
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_owned();
            }
            b"author-time" => c.author_time = value.parse().unwrap_or(0),
            b"summary" => c.summary = value,
            _ => {}
        }
    }
    Ok(blame)
}

/// `git blame --porcelain` of `path` at `commit`, within the runner's
/// timeout and output limits.
pub async fn blame(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    path: &RepoPath,
) -> Result<Blame, GitError> {
    let out = runner
        .repo(git_dir)
        // `--end-of-options` confuses blame's argument parsing; the commit
        // is a validated object ID, so it can't be taken for an option.
        .args([
            "blame",
            "--porcelain",
            "--no-progress",
            // Since 2.98, Git skips what `.git-blame-ignore-revs` lists on
            // the default branch. The page doesn't say so, so it shows all.
            "--no-ignore-revs-file",
            commit.as_str(),
            "--",
        ])
        .arg_bytes(path.as_bytes())
        // All but the lines of the file, which start with a tab.
        .cut_texts(Texts {
            ends: b"\n",
            is_text: |_, first| first != b'\t',
        })
        .run()
        .await?;
    parse_blame(&out.stdout)
}

#[cfg(test)]
mod blame_tests {
    use super::*;

    #[test]
    fn porcelain_is_parsed() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!(
            "{a} 1 1 2\nauthor Ann\nauthor-mail <ann@example.org>\nauthor-time 1700000000\nsummary First\nfilename f\n\tone\n{a} 2 2\n\ttwo\n{b} 1 3 1\nauthor Bob\nauthor-time 1700000100\nsummary Second line\nprevious {a} f\nfilename f\n\t\tthree\n"
        );
        let blame = parse_blame(out.as_bytes()).unwrap();
        assert_eq!(blame.lines.len(), 3);
        assert_eq!(blame.lines[1].text, b"two");
        assert_eq!(blame.lines[2].text, b"\tthree");
        assert_eq!(blame.lines[2].orig_line, 1);
        let ca = &blame.commits[&ObjectId::parse(a.as_bytes()).unwrap()];
        assert_eq!(ca.author_name, "Ann");
        assert_eq!(ca.author_email, "ann@example.org");
        assert_eq!(ca.summary, "First");
        assert_eq!(
            blame.commits[&blame.lines[2].commit].author_time,
            1_700_000_100
        );
        assert!(parse_blame(b"\torphan line\n").is_err());
    }
}

#[cfg(test)]
mod raw_tests {
    use super::{ChangedFile, parse_raw};

    #[test]
    fn raw_diff_is_parsed() {
        let z = "0".repeat(40);
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let out = format!(
            ":100644 100644 {a} {b} M\0x.txt\0:100644 100644 {a} {a} R100\0old.txt\0new.txt\0:100644 000000 {a} {z} D\0gone.txt\0"
        );
        let file = |path: &str, mode: &str, oid: &str| ChangedFile {
            path: path.into(),
            renamed_from: None,
            mode: mode.to_owned(),
            oid: oid.to_owned(),
        };
        let mut renamed = file("new.txt", "100644", &a);
        renamed.renamed_from = Some(b"old.txt".to_vec());
        let gone = file("gone.txt", "000000", &z);
        assert!(gone.is_deleted() && !renamed.is_deleted());
        let files = [file("x.txt", "100644", &b), renamed, gone];
        assert_eq!(parse_raw(out.as_bytes()), files);
    }
}

/// A file of a tree listed recursively: its full path, mode, and blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    pub path: Vec<u8>,
    /// Octal mode as Git writes it (`100644`, `100755`, `120000`).
    pub mode: String,
    pub oid: ObjectId,
}

/// Every blob (files and symbolic links, not submodules) of `commit`'s
/// tree, in Git's path order.
pub async fn tree_files(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
) -> Result<Vec<TreeFile>, GitError> {
    let out = runner
        .repo(git_dir)
        .args([
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--end-of-options",
            commit.as_str(),
        ])
        .run()
        .await?;
    parse_tree_files(&out.stdout)
}

fn parse_tree_files(out: &[u8]) -> Result<Vec<TreeFile>, GitError> {
    let mut files = Vec::new();
    for rec in out.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let tab = rec
            .iter()
            .position(|&b| b == b'\t')
            .ok_or(GitError::Protocol("ls-tree output"))?;
        let meta = String::from_utf8_lossy(&rec[..tab]);
        let mut parts = meta.split(' ');
        let (Some(mode), Some(kind), Some(oid)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(GitError::Protocol("ls-tree output"));
        };
        if kind != "blob" {
            continue;
        }
        files.push(TreeFile {
            path: rec[tab + 1..].to_vec(),
            mode: mode.to_owned(),
            oid: ObjectId::parse(oid).map_err(GitError::Protocol)?,
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tree_file_tests {
    #[test]
    fn blobs_are_listed_and_submodules_skipped() {
        let a = "a".repeat(40);
        let out = format!(
            "100644 blob {a}\tAGENTS.md\0120000 blob {a}\tCLAUDE.md\0160000 commit {a}\tvendor/x\0100644 blob {a}\tdocs/a b.md\0"
        );
        let files = super::parse_tree_files(out.as_bytes()).unwrap();
        let paths: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_slice(), f.mode.as_str()))
            .collect();
        assert_eq!(
            paths,
            [
                (&b"AGENTS.md"[..], "100644"),
                (b"CLAUDE.md", "120000"),
                (b"docs/a b.md", "100644"),
            ]
        );
        assert!(super::parse_tree_files(b"garbage\0").is_err());
    }
}

/// The commit that last changed an entry of a directory, with its subject
/// and committer time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LastChange {
    /// The entry's name in the directory.
    #[serde(with = "serde_bytes_b64")]
    pub name: Vec<u8>,
    pub commit: String,
    pub subject: String,
    /// Committer time, Unix seconds.
    pub time: i64,
}

/// Entry names are bytes; JSON keeps them as base64.
mod serde_bytes_b64 {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    pub fn serialize<S: serde::Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(b))
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s: String = serde::Deserialize::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

/// The time and subject of each of the commits, with one process; missing
/// ones are left out.
pub async fn subjects(
    runner: &Runner,
    git_dir: &Path,
    commits: impl Iterator<Item = &str>,
    timeout: std::time::Duration,
) -> Result<HashMap<String, (i64, String)>, GitError> {
    let distinct: HashSet<&str> = commits.collect();
    let mut found = HashMap::new();
    if distinct.is_empty() {
        return Ok(found);
    }
    let stdin = distinct.iter().flat_map(|c| [c.as_bytes(), b"\n"].concat());
    let out = runner
        .repo(git_dir)
        .args([
            "log",
            "--no-walk=unsorted",
            "--ignore-missing",
            "--stdin",
            "-z",
            "--format=%H%x00%ct%x00%s",
        ])
        .stdin(stdin.collect::<Vec<u8>>())
        .timeout(timeout)
        .cut_texts(Texts {
            ends: b"\0",
            is_text: |i, _| i % 3 == 2,
        })
        .run()
        .await?;
    let fields: Vec<&[u8]> = out.stdout.split(|b| *b == 0).collect();
    for [commit, time, subject] in fields.as_chunks().0 {
        let time = std::str::from_utf8(time).ok();
        found.insert(
            String::from_utf8_lossy(commit).trim().to_owned(),
            (
                time.and_then(|t| t.trim().parse().ok()).unwrap_or(0),
                String::from_utf8_lossy(subject).into_owned(),
            ),
        );
    }
    Ok(found)
}

/// A commit as CI workflows see it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadCommit {
    /// The whole message, but at most 64 KiB.
    pub message: String,
    /// In ISO 8601.
    pub committed_at: String,
    pub author_name: String,
    pub author_email: String,
}

/// What a commit says about itself.
pub async fn head_commit(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
) -> Result<Option<HeadCommit>, GitError> {
    let out = runner
        .repo(git_dir)
        .args([
            "log",
            "--no-color",
            "--max-count=1",
            "-z",
            "--format=%cI%x00%an%x00%ae%x00%B",
            "--end-of-options",
            commit.as_str(),
            "--",
        ])
        .cut_texts(Texts {
            ends: b"\0",
            is_text: |i, _| i == 1 || i == 2,
        })
        .run()
        .await?;
    const MAX_MESSAGE: usize = 64 * 1024;
    let mut fields = out.stdout.split(|b| *b == 0);
    let mut next = || Some(String::from_utf8_lossy(fields.next()?).into_owned());
    let mut read = || {
        Some(HeadCommit {
            committed_at: next()?,
            author_name: next()?,
            author_email: next()?,
            message: next()?,
        })
    };
    let mut found = read();
    if let Some(head) = &mut found {
        let end = head.message.floor_char_boundary(MAX_MESSAGE);
        head.message.truncate(end);
        head.message.truncate(head.message.trim_end().len());
    }
    Ok(found)
}

/// The commit that last changed each entry of `dir` at `commit`
/// (`git last-modified`), with subjects and times, within `timeout`.
/// Entries come back in Git's order; the caller sorts.
pub async fn last_changes(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    dir: &RepoPath,
    timeout: std::time::Duration,
) -> Result<Vec<LastChange>, GitError> {
    let started = std::time::Instant::now();
    let mut inv = runner
        .repo(git_dir)
        .args(["last-modified", "-z", "--end-of-options", commit.as_str()])
        .timeout(timeout);
    let prefix_len = if dir.is_root() {
        0
    } else {
        let mut spec = dir.pathspec();
        spec.push(b'/');
        inv = inv.arg("--").arg_bytes(&spec);
        dir.as_bytes().len() + 1
    };
    let out = inv.run().await?;
    let mut found: Vec<(Vec<u8>, String)> = Vec::new();
    for rec in out.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = rec.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let (oid, path) = (&rec[..tab], &rec[tab + 1..]);
        let Some(name) = path.get(prefix_len..) else {
            continue;
        };
        found.push((name.to_vec(), String::from_utf8_lossy(oid).into_owned()));
    }
    let commits = found.iter().map(|(_, c)| c.as_str());
    let info = subjects(
        runner,
        git_dir,
        commits,
        timeout.saturating_sub(started.elapsed()),
    )
    .await?;
    Ok(found
        .into_iter()
        .map(|(name, commit)| {
            let (time, subject) = info.get(&commit).cloned().unwrap_or_default();
            LastChange {
                name,
                commit,
                subject,
                time,
            }
        })
        .collect())
}

/// The files (blobs and symbolic links) in `dir` and below at `commit`,
/// as paths from the repository's root, at most `max`; `true` when there
/// were more.
pub async fn dir_files(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    dir: &RepoPath,
    max: usize,
) -> Result<(Vec<Vec<u8>>, bool), GitError> {
    let mut inv = runner.repo(git_dir).args([
        "ls-tree",
        "-r",
        "-z",
        "--name-only",
        "--full-tree",
        "--end-of-options",
        commit.as_str(),
    ]);
    if !dir.is_root() {
        let mut spec = dir.pathspec();
        spec.push(b'/');
        // Without `--`, which would be a path itself here.
        inv = inv.arg_bytes(&spec);
    }
    let out = inv.run().await?;
    let mut files: Vec<Vec<u8>> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|r| !r.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    let cut = files.len() > max;
    files.truncate(max);
    Ok((files, cut))
}

#[cfg(test)]
mod no_commands_tests {
    /// Every Git command here that diffs passes `--no-ext-diff`, and every
    /// one that shows content `--no-textconv`, so no attribute (the
    /// repository's `.gitattributes` among them) makes Git run a command.
    #[test]
    fn diffing_commands_never_run_external_diffs_or_textconv() {
        let sources = [
            ("browse.rs", include_str!("browse.rs")),
            ("changes.rs", include_str!("changes.rs")),
            ("linemap.rs", include_str!("linemap.rs")),
        ];
        let mut seen = 0;
        for (file, src) in sources {
            let lines: Vec<&str> = src.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let t = line.trim();
                let diffs = ["\"diff\",", "\"range-diff\",", "\"format-patch\","].contains(&t)
                    || (t == "\"log\","
                        && lines[i..]
                            .iter()
                            .take(12)
                            .any(|l| l.contains("\"--patch\"")));
                if !diffs {
                    continue;
                }
                seen += 1;
                let next: Vec<&str> = lines[i..].iter().take(12).copied().collect();
                let has = |o: &str| next.iter().any(|l| l.contains(o));
                assert!(
                    has("\"--no-ext-diff\""),
                    "{file}:{}: no --no-ext-diff",
                    i + 1
                );
                let names_only = has("\"--name-only\"") || has("\"--raw\"");
                assert!(
                    names_only || has("\"--no-textconv\""),
                    "{file}:{}: no --no-textconv",
                    i + 1
                );
            }
        }
        assert!(seen >= 8, "found only {seen} diffing commands");
    }
}
