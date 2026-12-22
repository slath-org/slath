// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What change identity needs from the commits of a merge request
//! revision: jj's header, the `Change-Id` trailer, the patch and its
//! `git patch-id --stable`, and whether jj recorded a conflict. Also
//! whether a commit only moved another one onto a new parent.

use std::collections::HashMap;
use std::path::Path;

use crate::object::ObjectId;
use crate::{GitError, ObjectReader, Runner};

/// One commit of a revision's stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCommit {
    pub oid: ObjectId,
    pub parent: Option<ObjectId>,
    /// The `change-id` header, if there's exactly one and it's valid.
    pub change_id: Option<String>,
    /// The value of the last `Change-Id` trailer.
    pub trailer: Option<String>,
    /// The value of the last `Agent-Session` trailer: an agent context
    /// record the commit names.
    pub agent_session: Option<String>,
    /// `git patch-id --stable`; `None` for an empty commit or when the
    /// patches were too large to read.
    pub patch_id: Option<String>,
    /// The commit's patch (empty when too large).
    pub patch: Vec<u8>,
    /// jj recorded a conflict: a `jj:trees` header, or `.jjconflict-*`
    /// entries in the root tree.
    pub conflicted: bool,
}

/// The value of the last `Change-Id` trailer of a commit message.
#[must_use]
pub fn change_id_trailer(message: &[u8]) -> Option<String> {
    trailer(message, "change-id")
}

/// The value of the last trailer `key` (any case) of a commit message: in
/// the message's last paragraph, which must consist of trailer lines
/// (`Token: value`, with indented continuation lines), as Git reads them.
#[must_use]
pub fn trailer(message: &[u8], key: &str) -> Option<String> {
    let wanted = key;
    let text = String::from_utf8_lossy(message);
    let body = text.trim_end();
    let last = body.rsplit("\n\n").next()?;
    // The subject alone isn't a trailer block.
    if last.len() == body.len() {
        return None;
    }
    let mut found = None;
    for line in last.lines() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let (key, value) = line.split_once(':')?;
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        if key.eq_ignore_ascii_case(wanted) {
            found = Some(value.trim().to_owned());
        }
    }
    found
}

/// Reads the stack commits `oids` (bottom first). Patches larger than
/// `max_patch_bytes` in total are left out, as are all patches with 0;
/// matching then relies on aliases.
pub async fn stack(
    runner: &Runner,
    git_dir: &Path,
    oids: &[ObjectId],
    max_patch_bytes: usize,
) -> Result<Vec<StackCommit>, GitError> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = ObjectReader::open(runner, git_dir).await?;
    let mut out = Vec::with_capacity(oids.len());
    for oid in oids {
        let c = reader.read_raw_commit(oid).await?;
        let change_id = c.change_id().map(str::to_owned);
        let mut conflicted = c.has_jj_trees_header();
        if !conflicted && let Some(tree) = c.tree().and_then(|t| ObjectId::parse(t).ok()) {
            conflicted = reader.read_tree(&tree).await?.iter().any(|e| {
                e.name.starts_with(b".jjconflict-base-") || e.name.starts_with(b".jjconflict-side-")
            });
        }
        out.push(StackCommit {
            oid: oid.clone(),
            parent: c.parents().next().and_then(|p| ObjectId::parse(p).ok()),
            change_id,
            trailer: change_id_trailer(&c.message),
            agent_session: trailer(&c.message, "agent-session"),
            patch_id: None,
            patch: Vec::new(),
            conflicted,
        });
    }
    if max_patch_bytes == 0 {
        return Ok(out);
    }
    let mut cmd = runner
        .repo(git_dir)
        .config("core.quotePath", "false")
        .args([
            "log",
            "--no-walk=unsorted",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--full-index",
            "--patch",
            "--format=commit %H",
            "--end-of-options",
        ]);
    for oid in oids {
        cmd = cmd.arg(oid.as_str());
    }
    let log = match cmd.arg("--").max_output(max_patch_bytes).run().await {
        Ok(o) => o.stdout,
        Err(GitError::Limit(crate::LimitKind::Output)) => return Ok(out),
        Err(e) => return Err(e),
    };
    let ids = runner
        .repo(git_dir)
        .args(["patch-id", "--stable"])
        .stdin(log.clone())
        .run()
        .await?
        .stdout;
    let mut patch_ids: HashMap<String, String> = HashMap::new();
    for line in String::from_utf8_lossy(&ids).lines() {
        if let Some((pid, commit)) = line.split_once(' ') {
            patch_ids.insert(commit.to_owned(), pid.to_owned());
        }
    }
    let mut patches: HashMap<String, Vec<u8>> = HashMap::new();
    let mut current: Option<(String, Vec<u8>)> = None;
    for line in log.split_inclusive(|b| *b == b'\n') {
        if let Some(rest) = line.strip_prefix(b"commit ") {
            if let Some((k, v)) = current.take() {
                patches.insert(k, v);
            }
            let oid = String::from_utf8_lossy(rest).trim().to_owned();
            current = Some((oid, Vec::new()));
        } else if let Some((_, v)) = current.as_mut() {
            v.extend_from_slice(line);
        }
    }
    if let Some((k, v)) = current {
        patches.insert(k, v);
    }
    for c in &mut out {
        c.patch_id = patch_ids.remove(c.oid.as_str());
        c.patch = patches.remove(c.oid.as_str()).unwrap_or_default();
    }
    Ok(out)
}

/// A version of a change, as [`only_rebased`] compares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub commit: ObjectId,
    pub parent: Option<ObjectId>,
    /// As in [`StackCommit::patch_id`].
    pub patch_id: Option<String>,
}

/// For each pair (earlier version, later version): whether the later one
/// is the earlier one on another parent and nothing else, so what a person
/// said about the earlier one holds for it.
///
/// Equal patch IDs aren't enough: `git patch-id` ignores whitespace, and
/// where the lines are. The same lines in another function, or outside an
/// `if`, have the same ID. So Git also repeats the rebase, and the later
/// commit must have exactly the files that gives. An empty commit, a merge
/// commit, or a patch too large to read has no patch ID and is never only
/// rebased, and neither is a rebase that conflicts.
pub async fn only_rebased(
    runner: &Runner,
    git_dir: &Path,
    pairs: &[(Placed, Placed)],
) -> Result<Vec<bool>, GitError> {
    let mut out = vec![false; pairs.len()];
    // (pair, the tree the later commit must have) of each rebase to repeat.
    let mut wanted: Vec<(usize, ObjectId)> = Vec::new();
    let mut input = String::new();
    let mut reader: Option<ObjectReader> = None;
    for (i, (old, new)) in pairs.iter().enumerate() {
        if old.patch_id.is_none() || old.patch_id != new.patch_id {
            continue;
        }
        if old.commit == new.commit {
            out[i] = true;
            continue;
        }
        let r = match &mut reader {
            Some(r) => r,
            none => none.insert(ObjectReader::open(runner, git_dir).await?),
        };
        let tree = tree_of(r, &new.commit).await?;
        match (&old.parent, &new.parent) {
            (a, b) if a == b => out[i] = tree_of(r, &old.commit).await? == tree,
            (Some(a), Some(b)) => {
                input.push_str(&format!(
                    "{} -- {} {}\n",
                    a.as_str(),
                    b.as_str(),
                    old.commit.as_str()
                ));
                wanted.push((i, tree));
            }
            _ => {}
        }
    }
    if wanted.is_empty() {
        return Ok(out);
    }
    let merged = runner
        .repo(git_dir)
        // A folder the target renamed would be a conflict here, though the
        // later commit left its files where they were.
        .config("merge.directoryRenames", "false")
        .args([
            "merge-tree",
            "--write-tree",
            "--stdin",
            "--name-only",
            "--no-messages",
        ])
        .stdin(input.into_bytes())
        .run()
        .await?
        .stdout;
    let merged = parse_merges(&merged).ok_or(GitError::Protocol("merge-tree output"))?;
    if merged.len() != wanted.len() {
        return Err(GitError::Protocol("merge-tree output"));
    }
    for ((i, tree), got) in wanted.into_iter().zip(merged) {
        out[i] = got == Some(tree);
    }
    Ok(out)
}

async fn tree_of(reader: &mut ObjectReader, commit: &ObjectId) -> Result<ObjectId, GitError> {
    let c = reader.read_raw_commit(commit).await?;
    c.tree()
        .and_then(|t| ObjectId::parse(t).ok())
        .ok_or(GitError::Protocol("commit without a tree"))
}

/// The output of `merge-tree --stdin --name-only --no-messages`: for each
/// merge its status, the tree, the paths with conflicts, and an empty
/// field, each ended by NUL. Gives the tree of each clean merge.
fn parse_merges(out: &[u8]) -> Option<Vec<Option<ObjectId>>> {
    let mut fields = out.strip_suffix(b"\0").unwrap_or(out).split(|b| *b == 0);
    let mut merges = Vec::new();
    while let Some(status) = fields.next() {
        let tree = ObjectId::parse(fields.next()?).ok()?;
        let conflicts = fields.by_ref().take_while(|p| !p.is_empty()).count();
        merges.push(match status {
            b"1" if conflicts == 0 => Some(tree),
            b"0" => None,
            _ => return None,
        });
    }
    Some(merges)
}

#[cfg(test)]
mod tests {
    use super::{change_id_trailer, parse_merges, trailer};

    #[test]
    fn merge_tree_batches() {
        const T: &str = "f42d8ffe3b46d0ffd0fcaf93d997d38a79286035";
        let clean = format!("1\0{T}\0\0");
        let conflict = format!("0\0{T}\0a file\0b\0\0");
        let parse = |s: &str| {
            parse_merges(s.as_bytes()).map(|v| v.iter().map(Option::is_some).collect::<Vec<_>>())
        };
        assert_eq!(parse(&clean), Some(vec![true]));
        assert_eq!(
            parse(&format!("{conflict}{clean}{conflict}")),
            Some(vec![false, true, false])
        );
        // Anything else is an error, never a clean merge.
        assert_eq!(parse(&format!("1\0{T}\0a file\0\0")), None);
        assert_eq!(parse(&format!("-1\0{T}\0\0")), None);
        assert_eq!(parse("1\0"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn agent_session_trailers_are_read_like_change_ids() {
        let m = b"Fix it\n\nBody.\n\nAgent-Session: 0190d3a4-0000-7000-8000-000000000001\nSigned-off-by: A <a@x>\n";
        assert_eq!(
            trailer(m, "agent-session").as_deref(),
            Some("0190d3a4-0000-7000-8000-000000000001")
        );
        assert_eq!(trailer(b"Agent-Session: x\n", "agent-session"), None);
        assert_eq!(
            trailer(b"S\n\nagent-session: y\n", "agent-session").as_deref(),
            Some("y")
        );
    }

    #[test]
    fn trailers() {
        let i = "I0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            change_id_trailer(format!("Subject\n\nBody.\n\nChange-Id: {i}\n").as_bytes()),
            Some(i.to_owned())
        );
        // The last one wins; other trailers and continuations are fine.
        assert_eq!(
            change_id_trailer(
                format!("S\n\nChange-Id: Iold\nSigned-off-by: A <a@b>\n  more\nChange-Id: {i}\n")
                    .as_bytes()
            ),
            Some(i.to_owned())
        );
        // Not in the last paragraph, or the paragraph isn't all trailers.
        assert_eq!(
            change_id_trailer(format!("S\n\nChange-Id: {i}\n\nText.\n").as_bytes()),
            None
        );
        assert_eq!(
            change_id_trailer(format!("S\n\nSome text\nChange-Id: {i}\n").as_bytes()),
            None
        );
        // The subject line alone is no trailer block.
        assert_eq!(
            change_id_trailer(format!("Change-Id: {i}\n").as_bytes()),
            None
        );
    }
}
