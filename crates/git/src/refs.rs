// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Ref writes by the server, and the names of the refs it reserves.
//!
//! Every ref the server writes goes through [`update_cas`]: the update
//! names the value it expects to replace, so a concurrent push or another
//! server task can never be overwritten silently.
//!
//! Reserved refs (clients can't push them):
//! - `refs/slath/mr/<mr-id>/r<seq>` pins each merge request revision so
//!   garbage collection keeps it; hidden from fetches.
//! - `refs/slath/mr/<mr-id>/incoming` holds the latest fetched head of a
//!   merge request from a fork; hidden from fetches.
//! - `refs/slath/ci/<run-id>` pins the commit of a CI run in the same way.
//! - `refs/merge-requests/<n>/head` points at a merge request's current
//!   head; advertised, so clients can fetch it.

use std::path::Path;

use slath_core::ids::{MergeRequestId, ReleaseId, RunId};

use crate::args::RefName;
use crate::error::GitError;
use crate::object::ObjectId;
use crate::runner::Runner;

/// Why a compare-and-swap update didn't happen.
#[derive(Debug, thiserror::Error)]
pub enum RefUpdateError {
    /// The ref doesn't have the expected value; `current` is what it has.
    #[error("the ref changed concurrently")]
    Conflict { current: Option<ObjectId> },
    #[error(transparent)]
    Git(#[from] GitError),
}

/// The pin of a merge request revision.
#[must_use]
pub fn mr_revision_pin(mr: MergeRequestId, seq: u32) -> RefName {
    reserved(format!("refs/slath/mr/{}/r{seq}", mr.as_uuid()))
}

/// The pin of the commit that a CI run is about.
#[must_use]
pub fn ci_run_pin(run: RunId) -> RefName {
    reserved(format!("refs/slath/ci/{}", run.as_uuid()))
}

/// The pin of what the tag of a release pointed to.
#[must_use]
pub fn release_pin(release: ReleaseId) -> RefName {
    reserved(format!("refs/slath/releases/{}", release.as_uuid()))
}

/// The latest fetched head of a merge request from a fork.
#[must_use]
pub fn mr_incoming(mr: MergeRequestId) -> RefName {
    reserved(format!("refs/slath/mr/{}/incoming", mr.as_uuid()))
}

/// The advertised head of merge request `number`.
#[must_use]
pub fn mr_head(number: u32) -> RefName {
    reserved(format!("refs/merge-requests/{number}/head"))
}

/// The commit that the merge queue tests for merge request `number`.
#[must_use]
pub fn mr_queued(number: u32) -> RefName {
    reserved(format!("refs/merge-requests/{number}/queued"))
}

/// The branch that shows fork merge request `number` in its target
/// (`refs/heads/mr/<n>`): written by the server, hidden from fetches except
/// for the people involved, and updated by maintainer edits pushed to it.
#[must_use]
pub fn mr_branch(number: u32) -> RefName {
    RefName::parse(format!("refs/heads/mr/{number}").into_bytes())
        .unwrap_or_else(|_| reserved(format!("refs/heads/mr/{number}")))
}

/// The prefix of [`mr_branch`]es.
pub const MR_BRANCH_PREFIX: &[u8] = b"refs/heads/mr/";

/// A temporary ref for fetching a fork's parent branch, unique within this
/// process and over restarts.
#[must_use]
pub fn sync_temp() -> RefName {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    reserved(format!("refs/slath/sync/{t}-{}-{n}", std::process::id()))
}

fn reserved(name: String) -> RefName {
    // Built from a UUID or numbers only, so always a valid ref name.
    RefName::parse(name).unwrap_or_else(|_| unreachable!("reserved ref names are valid"))
}

/// The value of a ref, or `None` if it doesn't exist. Symbolic refs aren't
/// followed: the server never creates any.
pub async fn read(
    runner: &Runner,
    git_dir: &Path,
    name: &RefName,
) -> Result<Option<ObjectId>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", "--format=%(objectname) %(refname)"])
        .arg("--end-of-options")
        .arg_bytes(name.as_bytes())
        .output()
        .await?;
    if !out.status.success() {
        return Err(GitError::Failed {
            status: out.status,
            stderr: out.stderr,
        });
    }
    // `for-each-ref` matches prefixes at `/` boundaries; keep the exact name.
    for line in out.stdout.split(|&b| b == b'\n') {
        if let Some(sp) = line.iter().position(|&b| b == b' ')
            && &line[sp + 1..] == name.as_bytes()
        {
            return ObjectId::parse(&line[..sp])
                .map(Some)
                .map_err(GitError::Protocol);
        }
    }
    Ok(None)
}

/// Every ref of the repository with its value, sorted by name. Symbolic
/// refs are left out: the server never creates any.
pub async fn list_all(
    runner: &Runner,
    git_dir: &Path,
) -> Result<Vec<(RefName, ObjectId)>, GitError> {
    let out = runner
        .repo(git_dir)
        .args([
            "for-each-ref",
            "--format=%(if)%(symref)%(then)%(else)%(objectname) %(refname)%(end)",
        ])
        .run()
        .await?;
    let mut refs = Vec::new();
    for line in out.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let sp = line
            .iter()
            .position(|&b| b == b' ')
            .ok_or(GitError::Protocol("unexpected for-each-ref output"))?;
        let oid = ObjectId::parse(&line[..sp]).map_err(GitError::Protocol)?;
        let name = RefName::parse(&line[sp + 1..]).map_err(GitError::Protocol)?;
        refs.push((name, oid));
    }
    Ok(refs)
}

/// Creates all of `refs` in one transaction, in a repository that has none
/// of them yet (a restore): afterwards either every one exists or none
/// does. Git refuses a ref to an object the repository doesn't have.
pub async fn create_all(
    runner: &Runner,
    git_dir: &Path,
    refs: &[(RefName, ObjectId)],
) -> Result<(), GitError> {
    if refs.is_empty() {
        return Ok(());
    }
    let mut stdin = Vec::new();
    for (name, oid) in refs {
        stdin.extend_from_slice(b"create ");
        stdin.extend_from_slice(name.as_bytes());
        stdin.push(0);
        stdin.extend_from_slice(oid.as_str().as_bytes());
        stdin.push(0);
    }
    runner
        .repo(git_dir)
        .args(["update-ref", "--no-deref", "-z", "--stdin"])
        .stdin(stdin)
        .run()
        .await?;
    Ok(())
}

/// Sets `name` to `new` if it currently is `expected` (`None`: it must not
/// exist). `new = None` deletes the ref. On a mismatch, nothing changes and
/// the current value is returned in [`RefUpdateError::Conflict`].
pub async fn update_cas(
    runner: &Runner,
    git_dir: &Path,
    name: &RefName,
    new: Option<&ObjectId>,
    expected: Option<&ObjectId>,
) -> Result<(), RefUpdateError> {
    const ZERO: &str = "0000000000000000000000000000000000000000";
    let mut line = Vec::new();
    match new {
        Some(n) => {
            line.extend_from_slice(b"update ");
            line.extend_from_slice(name.as_bytes());
            line.push(0);
            line.extend_from_slice(n.as_str().as_bytes());
        }
        None => {
            line.extend_from_slice(b"delete ");
            line.extend_from_slice(name.as_bytes());
        }
    }
    line.push(0);
    line.extend_from_slice(expected.map_or(ZERO, ObjectId::as_str).as_bytes());
    line.push(0);
    let out = runner
        .repo(git_dir)
        .args(["update-ref", "--no-deref", "-z", "--stdin"])
        .stdin(line)
        .output()
        .await?;
    if out.status.success() {
        crate::durable::sync_refs(git_dir, [name]).await;
        return Ok(());
    }
    // Tell a lost race from other failures by looking at the ref again.
    let current = read(runner, git_dir, name).await?;
    if current.as_ref() != expected {
        return Err(RefUpdateError::Conflict { current });
    }
    Err(RefUpdateError::Git(GitError::Failed {
        status: out.status,
        stderr: out.stderr,
    }))
}

/// Points `name` at `new` whatever it was before, for refs only the server
/// writes. Each step is still a compare-and-swap, retried a few times when
/// another task moved the ref in between.
pub async fn set(
    runner: &Runner,
    git_dir: &Path,
    name: &RefName,
    new: &ObjectId,
) -> Result<(), RefUpdateError> {
    let mut current = read(runner, git_dir, name).await?;
    for _ in 0..5 {
        if current.as_ref() == Some(new) {
            return Ok(());
        }
        match update_cas(runner, git_dir, name, Some(new), current.as_ref()).await {
            Err(RefUpdateError::Conflict { current: c }) => current = c,
            other => return other,
        }
    }
    Err(RefUpdateError::Conflict { current })
}

/// True if `oid` names a commit in the repository.
pub async fn commit_exists(
    runner: &Runner,
    git_dir: &Path,
    oid: &ObjectId,
) -> Result<bool, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["cat-file", "-e"])
        .arg(format!("{}^{{commit}}", oid.as_str()))
        .output()
        .await?;
    Ok(out.status.success())
}

/// Pins revision `seq` of a merge request at `head`. Pinning the same
/// commit again is a no-op; a pin is never moved to another commit.
pub async fn pin_revision(
    runner: &Runner,
    git_dir: &Path,
    mr: MergeRequestId,
    seq: u32,
    head: &ObjectId,
) -> Result<(), RefUpdateError> {
    let name = mr_revision_pin(mr, seq);
    match update_cas(runner, git_dir, &name, Some(head), None).await {
        Err(RefUpdateError::Conflict { current: Some(c) }) if &c == head => Ok(()),
        other => other,
    }
}

/// The refs whose names start with `prefix`, which ends with a `/`.
async fn list_under(
    runner: &Runner,
    git_dir: &Path,
    prefix: &str,
) -> Result<Vec<(RefName, ObjectId)>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["for-each-ref", "--format=%(objectname) %(refname)"])
        .arg("--end-of-options")
        .arg(prefix)
        .run()
        .await?;
    let mut refs = Vec::new();
    for line in out.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        if let Some(sp) = line.iter().position(|&b| b == b' ')
            && let (Ok(oid), Ok(name)) = (
                ObjectId::parse(&line[..sp]),
                RefName::parse(&line[sp + 1..]),
            )
        {
            refs.push((name, oid));
        }
    }
    Ok(refs)
}

/// The CI runs that have a pin, and what it points to.
pub async fn ci_run_pins(
    runner: &Runner,
    git_dir: &Path,
) -> Result<Vec<(RunId, ObjectId)>, GitError> {
    let prefix = "refs/slath/ci/";
    let refs = list_under(runner, git_dir, prefix).await?;
    let run = |name: &RefName| {
        let name = std::str::from_utf8(name.as_bytes()).ok()?;
        name.strip_prefix(prefix)?.parse().ok()
    };
    let pins = refs.into_iter();
    Ok(pins
        .filter_map(|(name, oid)| Some((run(&name)?, oid)))
        .collect())
}

/// Removes pins of CI runs, all with one process. Either all of them go or
/// none.
pub async fn remove_ci_run_pins(
    runner: &Runner,
    git_dir: &Path,
    pins: &[(RunId, ObjectId)],
) -> Result<(), GitError> {
    if pins.is_empty() {
        return Ok(());
    }
    let mut stdin = Vec::new();
    for (run, oid) in pins {
        stdin.extend_from_slice(b"delete ");
        stdin.extend_from_slice(ci_run_pin(*run).as_bytes());
        stdin.push(0);
        stdin.extend_from_slice(oid.as_str().as_bytes());
        stdin.push(0);
    }
    runner
        .repo(git_dir)
        .args(["update-ref", "--no-deref", "-z", "--stdin"])
        .stdin(stdin)
        .run()
        .await?;
    Ok(())
}

/// Removes every reserved ref of a merge request (its pins and incoming
/// head) and its advertised head, when the merge request itself is deleted.
pub async fn remove_mr_refs(
    runner: &Runner,
    git_dir: &Path,
    mr: MergeRequestId,
    number: u32,
) -> Result<(), RefUpdateError> {
    let prefix = format!("refs/slath/mr/{}/", mr.as_uuid());
    let mut refs = list_under(runner, git_dir, &prefix).await?;
    let head = mr_head(number);
    if let Some(oid) = read(runner, git_dir, &head).await? {
        refs.push((head, oid));
    }
    for (name, oid) in refs {
        match update_cas(runner, git_dir, &name, None, Some(&oid)).await {
            Ok(()) | Err(RefUpdateError::Conflict { current: None }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names() {
        let id = MergeRequestId::new();
        let pin = mr_revision_pin(id, 3);
        assert!(pin.is_reserved());
        assert_eq!(
            pin.as_bytes(),
            format!("refs/slath/mr/{}/r3", id.as_uuid()).as_bytes()
        );
        assert!(mr_incoming(id).is_reserved());
        assert_eq!(mr_head(12).as_bytes(), b"refs/merge-requests/12/head");
        assert!(mr_head(12).is_reserved());
    }
}
