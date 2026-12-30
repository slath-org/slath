// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What later changes do to one that has landed: whether they undo it
//! exactly, or change lines that it brought.
//!
//! Only trees and history count. Messages such as "This reverts …" are never
//! read.

use std::collections::HashSet;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::merge::{TreeMerge, merge_trees};
use crate::object::ObjectId;
use crate::{GitError, LimitKind, Runner};

/// A change of a branch: the commit before, and the one after.
pub type Step<'a> = (&'a ObjectId, &'a ObjectId);

/// Lines `start..start + count` of a file, counted from 1.
type Lines = (u32, u32);

/// In how many places of a file blame is asked for lines: each is an
/// argument.
const MAX_PLACES: usize = 1000;

/// The patch from one commit to another without context, with renames as a
/// deletion and an addition. `None` if it's longer than `max` bytes.
async fn patch(
    runner: &Runner,
    git_dir: &Path,
    (from, to): Step<'_>,
    max: usize,
    ignored_submodules: &str,
) -> Result<Option<Vec<u8>>, GitError> {
    let result = runner
        .repo(git_dir)
        // Paths as they are, except for quotes, backslashes, and controls.
        .config("core.quotePath", "false")
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-prefix",
            "--text",
            "--unified=0",
            "--inter-hunk-context=0",
            "--diff-algorithm=myers",
        ])
        .arg(format!("--ignore-submodules={ignored_submodules}"))
        .args(["--end-of-options", from.as_str(), to.as_str()])
        .max_output(max)
        .run()
        .await;
    match result {
        Ok(out) => Ok(Some(out.stdout)),
        Err(GitError::Limit(LimitKind::Output)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A digest of the lines that a patch adds and removes in each file,
/// wherever they are. The lines of a patch start with `+`, `-`, or `\`, so
/// what else is there comes from Git.
fn digest(patch: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for line in patch.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"@@ ") {
            hash.update(b"@@\n");
        } else if !line.starts_with(b"index ") {
            hash.update(line);
        }
    }
    hash.finalize().into()
}

/// What finds steps that may do the same: their digests are equal. `None`
/// if the patch is longer than `max` bytes.
pub async fn patch_digest(
    runner: &Runner,
    git_dir: &Path,
    step: Step<'_>,
    max: usize,
) -> Result<Option<[u8; 32]>, GitError> {
    let patch = patch(runner, git_dir, step, max, "none").await?;
    Ok(patch.as_deref().map(digest))
}

/// Whether `later` does nothing but undo `landed`: undoing it in the commit
/// before `later` has to give the same files. What changes nothing undoes
/// nothing.
pub async fn undoes(
    runner: &Runner,
    git_dir: &Path,
    landed: Step<'_>,
    later: Step<'_>,
) -> Result<bool, GitError> {
    let undone = merge_trees(runner, git_dir, Some(landed.1), later.0, landed.0).await?;
    let TreeMerge::Clean(tree) = undone else {
        return Ok(false);
    };
    let of = |commit: &ObjectId| format!("{}^{{tree}}", commit.as_str());
    let out = runner
        .repo(git_dir)
        // It would repeat `--end-of-options`; both are object IDs.
        .arg("rev-parse")
        .args([of(later.0), of(later.1)])
        .run()
        .await?;
    let mut trees = out.stdout.split(|b| *b == b'\n');
    let (before, after) = (trees.next(), trees.next());
    Ok(before != after && after == Some(tree.as_str().as_bytes()))
}

/// The commits of a branch after `since`, newest first, each with the one
/// before it: merge commits stand for all that they brought. Empty if `since`
/// isn't on that line, as after a forced push; `None` if there are more than
/// `max`.
pub async fn steps(
    runner: &Runner,
    git_dir: &Path,
    since: &ObjectId,
    head: &ObjectId,
    max: usize,
) -> Result<Option<Vec<(ObjectId, ObjectId)>>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["rev-list", "--first-parent", "--parents"])
        .arg(format!("--max-count={}", max.saturating_add(1)))
        .args(["--end-of-options", head.as_str()])
        .arg(format!("^{}", since.as_str()))
        .run()
        .await?;
    let bad = || GitError::Protocol("unexpected rev-list output");
    let mut found = Vec::new();
    for line in out.stdout.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let mut ids = line.split(|b| *b == b' ').map(ObjectId::parse);
        let commit = ids.next().ok_or_else(bad)?.map_err(|_| bad())?;
        let Some(parent) = ids.next() else {
            // Another history, which `since` isn't part of.
            return Ok(Some(Vec::new()));
        };
        found.push((parent.map_err(|_| bad())?, commit));
    }
    if found.len() > max {
        return Ok(None);
    }
    if found.last().is_some_and(|(parent, _)| parent != since) {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(found))
}

/// The commits on a branch's own line after `since` whose lines `later`
/// removes or replaces. Which commit a submodule points to isn't a line that
/// blame could look for. `None` if its patch has more than `max` bytes or
/// files, or too many places in one file.
pub async fn changes_lines_of(
    runner: &Runner,
    git_dir: &Path,
    later: Step<'_>,
    since: &ObjectId,
    (max_bytes, max_files): (usize, usize),
) -> Result<Option<HashSet<ObjectId>>, GitError> {
    let Some(patch) = patch(runner, git_dir, later, max_bytes, "all").await? else {
        return Ok(None);
    };
    let files = removed_lines(&patch);
    if files.len() > max_files || files.iter().any(|(_, places)| places.len() > MAX_PLACES) {
        return Ok(None);
    }
    let mut commits = HashSet::new();
    for (path, lines) in files {
        let mut cmd = runner.repo(git_dir).args([
            "blame",
            "--incremental",
            "--first-parent",
            "--no-progress",
            // Otherwise, a file in the repository could keep a commit out.
            "--no-ignore-revs-file",
        ]);
        for (start, count) in lines {
            cmd = cmd.arg(format!("-L{start},+{count}"));
        }
        // Blame doesn't take `--end-of-options`; both are object IDs.
        let out = cmd
            .arg(format!("{}..{}", since.as_str(), later.0.as_str()))
            .arg("--")
            .arg_bytes(&path)
            .run()
            .await?;
        commits.extend(blamed(&out.stdout));
    }
    Ok(Some(commits))
}

/// The commits that `git blame --incremental` names, without those at which
/// it stopped looking.
fn blamed(out: &[u8]) -> Vec<ObjectId> {
    let mut commits: Vec<ObjectId> = Vec::new();
    let mut old = HashSet::new();
    let mut current = None;
    for line in out.split(|b| *b == b'\n') {
        // `<oid> <line there> <line here> <count>`, then `<key> <value>`.
        let mut fields = line.split(|b| *b == b' ');
        let first = fields.next().unwrap_or_default();
        if let Ok(oid) = ObjectId::parse(first)
            && fields.count() == 3
        {
            commits.push(oid.clone());
            current = Some(oid);
        } else if line == b"boundary"
            && let Some(oid) = &current
        {
            old.insert(oid.clone());
        }
    }
    commits.retain(|oid| !old.contains(oid));
    commits
}

/// The lines that a patch without context removes, per file.
fn removed_lines(patch: &[u8]) -> Vec<(Vec<u8>, Vec<Lines>)> {
    let mut files: Vec<(Vec<u8>, Vec<Lines>)> = Vec::new();
    // What the hunk still has: a removed line can look like a header.
    let mut left = 0u32;
    for line in patch.split(|b| *b == b'\n') {
        if left > 0 && matches!(line.first(), Some(b'-' | b'+')) {
            left -= 1;
        } else if let Some(path) = line.strip_prefix(b"--- ") {
            files.push((unquote(path), Vec::new()));
        } else if let Some(hunk) = line.strip_prefix(b"@@ -") {
            let mut sides = hunk.split(|b| *b == b' ');
            let old = lines(sides.next().unwrap_or_default());
            let new = sides.next().and_then(|n| n.strip_prefix(b"+"));
            let new = lines(new.unwrap_or_default());
            left = old.1.saturating_add(new.1);
            if let Some((_, removed)) = files.last_mut()
                && old.1 > 0
            {
                removed.push(old);
            }
        }
    }
    files.retain(|(_, lines)| !lines.is_empty());
    files
}

/// `12,3`, or `12` for a single line.
fn lines(range: &[u8]) -> Lines {
    let mut numbers = range.split(|b| *b == b',').map(|n| {
        let n = std::str::from_utf8(n).unwrap_or_default();
        n.parse().unwrap_or(0)
    });
    (numbers.next().unwrap_or(0), numbers.next().unwrap_or(1))
}

/// A path as patches write it: Git ends one with a space by a tab, and puts
/// one with quotes, backslashes, or controls between quotes.
fn unquote(path: &[u8]) -> Vec<u8> {
    let path = path.strip_suffix(b"\t").unwrap_or(path);
    let quoted = path.strip_prefix(b"\"").and_then(|p| p.strip_suffix(b"\""));
    let Some(quoted) = quoted else {
        return path.to_vec();
    };
    let mut out = Vec::with_capacity(quoted.len());
    let mut rest = quoted.iter().copied();
    while let Some(b) = rest.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match rest.next() {
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b't') => out.push(b'\t'),
            Some(b'n') => out.push(b'\n'),
            Some(b'v') => out.push(11),
            Some(b'f') => out.push(12),
            Some(b'r') => out.push(b'\r'),
            Some(high @ b'0'..=b'3') => {
                let mut digit = || rest.next().unwrap_or(b'0').wrapping_sub(b'0') & 7;
                let (mid, low) = (digit(), digit());
                out.push(((high - b'0') << 6) | (mid << 3) | low);
            }
            Some(b) => out.push(b),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{digest, removed_lines, unquote};

    #[test]
    fn a_digest_is_about_the_lines_and_not_their_place() {
        let patch = |at: &str, blob: &str, line: &str| {
            digest(
                format!(
                    "diff --git a a\nindex {blob} 100644\n--- a\n+++ a\n@@ {at} @@ fn x\n+{line}\n"
                )
                .as_bytes(),
            )
        };
        let one = patch("-1,0 +2", "1..2", "index 7");
        assert_eq!(one, patch("-9,0 +10", "3..4", "index 7"));
        assert_ne!(one, patch("-1,0 +2", "1..2", "index 8"));
        assert_ne!(one, patch("-1,0 +2", "1..2", " index 7"));
    }

    #[test]
    fn removed_lines_are_read_per_file() {
        let patch =
            b"diff --git a a\n--- a\n+++ a\n@@ -3 +3,2 @@ x\n--- b\n++++ c\n+d\n@@ -9,2 +10,0 @@\n\
            -e\n-f\ndiff --git b b\n--- /dev/null\n+++ b\n@@ -0,0 +1 @@\n+@@ -1 +1 @@\n";
        assert_eq!(
            removed_lines(patch),
            [(b"a".to_vec(), vec![(3, 1), (9, 2)])]
        );
    }

    #[test]
    fn paths_are_read_as_git_writes_them() {
        assert_eq!(unquote(b"a b\t"), b"a b");
        assert_eq!(unquote(br#""a\"b\\c\td\001""#), b"a\"b\\c\td\x01");
        assert_eq!(unquote("\u{fc}".as_bytes()), "\u{fc}".as_bytes());
    }
}
