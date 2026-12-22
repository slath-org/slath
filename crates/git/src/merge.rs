// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-side merges without a worktree: trees come from
//! `git merge-tree --write-tree`, commit objects are built byte for byte
//! and written with `git hash-object` (keeping `change-id` and unknown
//! headers, dropping signatures), and refs move only through
//! [`crate::refs::update_cas`].

use std::path::Path;

use crate::commit::{Header, RawCommit};
use crate::object::ObjectId;
use crate::{GitError, Runner};

/// The result of a three-way merge of trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeMerge {
    Clean(ObjectId),
    /// The paths with conflicts.
    Conflicts(Vec<String>),
}

/// Whether `a` is an ancestor of (or equal to) `b`.
pub async fn is_ancestor(
    runner: &Runner,
    git_dir: &Path,
    a: &ObjectId,
    b: &ObjectId,
) -> Result<bool, GitError> {
    let out = runner
        .repo(git_dir)
        .args([
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            a.as_str(),
            b.as_str(),
        ])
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

/// Merges `theirs` into `ours`, with `base` as the merge base (by default
/// Git's), and writes the resulting tree.
pub async fn merge_trees(
    runner: &Runner,
    git_dir: &Path,
    base: Option<&ObjectId>,
    ours: &ObjectId,
    theirs: &ObjectId,
) -> Result<TreeMerge, GitError> {
    let mut cmd = runner
        .repo(git_dir)
        .config("core.quotePath", "false")
        .args([
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            "--no-messages",
        ]);
    if let Some(b) = base {
        cmd = cmd.arg(format!("--merge-base={}", b.as_str()));
    }
    let out = cmd
        .args(["--end-of-options", ours.as_str(), theirs.as_str()])
        .output()
        .await?;
    let mut parts = out.stdout.split(|b| *b == 0);
    let tree = parts.next().map(|t| t.trim_ascii()).unwrap_or_default();
    match out.status.code() {
        Some(0) => Ok(TreeMerge::Clean(
            ObjectId::parse(tree).map_err(|_| GitError::Protocol("merge-tree output"))?,
        )),
        Some(1) => {
            let mut files: Vec<String> = parts
                .take_while(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            files.dedup();
            Ok(TreeMerge::Conflicts(files))
        }
        _ => Err(GitError::Failed {
            status: out.status,
            stderr: out.stderr,
        }),
    }
}

/// Writes a commit object.
pub async fn write_commit(
    runner: &Runner,
    git_dir: &Path,
    c: &RawCommit,
) -> Result<ObjectId, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(c.to_bytes())
        .run()
        .await?;
    ObjectId::parse(out.stdout.trim_ascii()).map_err(|_| GitError::Protocol("hash-object output"))
}

fn header(name: &str, value: impl Into<Vec<u8>>) -> Header {
    Header {
        name: name.as_bytes().to_vec(),
        value: Some(value.into()),
    }
}

/// A rewritten copy of `c` (rebase): new tree, parents, and committer;
/// signatures dropped; `change-id` set to `change_id` if given (in place,
/// or after the committer). Every other header, including unknown ones
/// (a second tree or parent after the committer is one), keeps its bytes
/// and order.
#[must_use]
pub fn rewrite(
    c: &RawCommit,
    tree: &ObjectId,
    parents: &[ObjectId],
    committer: &str,
    change_id: Option<&str>,
) -> RawCommit {
    let mut headers: Vec<Header> = Vec::with_capacity(c.headers.len() + 1);
    let mut wrote_parents = false;
    let mut wrote_change_id = false;
    let own = c.own_headers();
    for (i, h) in c.headers.iter().enumerate() {
        match h.name.as_slice() {
            b"tree" | b"parent" | b"author" | b"committer" if i >= own => headers.push(h.clone()),
            b"tree" => headers.push(header("tree", tree.as_str())),
            b"parent" => {
                if !wrote_parents {
                    headers.extend(parents.iter().map(|p| header("parent", p.as_str())));
                    wrote_parents = true;
                }
            }
            b"committer" => {
                if !wrote_parents {
                    // A root commit gains its parents before the author.
                    wrote_parents = true;
                }
                headers.push(header("committer", committer));
            }
            b"gpgsig" | b"gpgsig-sha256" => {}
            b"change-id" => {
                if let Some(id) = change_id {
                    if !wrote_change_id {
                        headers.push(header("change-id", id));
                        wrote_change_id = true;
                    }
                } else {
                    headers.push(h.clone());
                }
            }
            b"author" if !wrote_parents => {
                headers.extend(parents.iter().map(|p| header("parent", p.as_str())));
                wrote_parents = true;
                headers.push(h.clone());
            }
            _ => headers.push(h.clone()),
        }
    }
    if let (Some(id), false) = (change_id, wrote_change_id) {
        let at = headers
            .iter()
            .position(|h| h.name == b"committer")
            .map_or(headers.len(), |i| i + 1);
        headers.insert(at, header("change-id", id));
    }
    RawCommit::new(headers, c.message.clone())
}

/// A new commit (merge commit or squash).
#[must_use]
pub fn new_commit(
    tree: &ObjectId,
    parents: &[ObjectId],
    author: &str,
    committer: &str,
    change_id: Option<&str>,
    message: &str,
) -> RawCommit {
    let mut headers = vec![header("tree", tree.as_str())];
    headers.extend(parents.iter().map(|p| header("parent", p.as_str())));
    headers.push(header("author", author));
    headers.push(header("committer", committer));
    if let Some(id) = change_id {
        headers.push(header("change-id", id));
    }
    let mut msg = message.trim_end().as_bytes().to_vec();
    msg.push(b'\n');
    RawCommit::new(headers, msg)
}

/// A tree entry as `git ls-tree -z` prints it: mode, type, object, name.
struct TreeEntry {
    mode: Vec<u8>,
    kind: Vec<u8>,
    oid: Vec<u8>,
    name: Vec<u8>,
}

async fn read_tree(
    runner: &Runner,
    git_dir: &Path,
    tree: &str,
) -> Result<Vec<TreeEntry>, GitError> {
    let out = runner
        .repo(git_dir)
        .args(["ls-tree", "-z", "--end-of-options", tree])
        .run()
        .await?;
    let mut entries = Vec::new();
    for rec in out.stdout.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let tab = rec
            .iter()
            .position(|&b| b == b'\t')
            .ok_or(GitError::Protocol("ls-tree output"))?;
        let mut meta = rec[..tab].splitn(3, |&b| b == b' ');
        let (Some(mode), Some(kind), Some(oid)) = (meta.next(), meta.next(), meta.next()) else {
            return Err(GitError::Protocol("ls-tree output"));
        };
        entries.push(TreeEntry {
            mode: mode.to_vec(),
            kind: kind.to_vec(),
            oid: oid.to_vec(),
            name: rec[tab + 1..].to_vec(),
        });
    }
    Ok(entries)
}

async fn write_tree(
    runner: &Runner,
    git_dir: &Path,
    entries: &[TreeEntry],
) -> Result<ObjectId, GitError> {
    // `git mktree` doesn't sync what it writes, whatever `core.fsync` says.
    // `--literally` leaves out checks that a pushed tree may not pass, such
    // as for a file that was named `.git` long ago.
    let out = runner
        .repo(git_dir)
        .args(["hash-object", "-t", "tree", "-w", "--stdin", "--literally"])
        .stdin(tree_object(entries)?)
        .run()
        .await?;
    ObjectId::parse(out.stdout.trim_ascii()).map_err(|_| GitError::Protocol("hash-object output"))
}

/// The content of a tree object with `entries`: modes without leading
/// zeros, binary object IDs, and sorted by name, where a directory's ends
/// with a slash.
fn tree_object(entries: &[TreeEntry]) -> Result<Vec<u8>, GitError> {
    let mut sorted: Vec<(Vec<u8>, &TreeEntry)> = entries
        .iter()
        .map(|e| {
            let mut key = e.name.clone();
            if e.kind == b"tree" {
                key.push(b'/');
            }
            (key, e)
        })
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (_, e) in sorted {
        let zeros = e.mode.iter().take_while(|b| **b == b'0').count();
        out.extend_from_slice(&e.mode[zeros..]);
        out.push(b' ');
        out.extend_from_slice(&e.name);
        out.push(0);
        let hex = std::str::from_utf8(&e.oid).ok().filter(|h| h.len() == 40);
        let hex = hex.ok_or(GitError::Protocol("object ID in a tree"))?;
        for i in (0..hex.len()).step_by(2) {
            let byte = hex
                .get(i..i + 2)
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(byte.ok_or(GitError::Protocol("object ID in a tree"))?);
        }
    }
    Ok(out)
}

/// The tree of `commit` with the regular file at `path` replaced by
/// `content` (its mode kept), without a worktree or index. `None` if
/// there's no regular file at `path`.
pub async fn replace_file(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    path: &[u8],
    content: Vec<u8>,
) -> Result<Option<ObjectId>, GitError> {
    put_file(runner, git_dir, commit, path, content, false).await
}

/// [`replace_file`], or the tree with a new regular file (`100644`) at
/// `path` and the directories it needs when there's nothing there. `None`
/// if something other than a regular file or directory is in the way.
pub async fn set_file(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    path: &[u8],
    content: Vec<u8>,
) -> Result<Option<ObjectId>, GitError> {
    put_file(runner, git_dir, commit, path, content, true).await
}

async fn put_file(
    runner: &Runner,
    git_dir: &Path,
    commit: &ObjectId,
    path: &[u8],
    content: Vec<u8>,
    create: bool,
) -> Result<Option<ObjectId>, GitError> {
    let parts: Vec<&[u8]> = path.split(|&b| b == b'/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == b"." || *p == b".." || p.contains(&0))
    {
        return Ok(None);
    }
    let out = runner
        .repo(git_dir)
        .args(["hash-object", "-t", "blob", "-w", "--stdin"])
        .stdin(content)
        .run()
        .await?;
    let blob = out.stdout.trim_ascii().to_vec();
    // The trees along the path, root first; `None` past the last one that
    // exists.
    let mut tree = Some(format!("{}^{{tree}}", commit.as_str()));
    let mut levels = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let mut entries = match &tree {
            Some(t) => read_tree(runner, git_dir, t).await?,
            None => Vec::new(),
        };
        let last = i + 1 == parts.len();
        let pos = match entries.iter().position(|e| e.name == *part) {
            Some(pos) => {
                let e = &entries[pos];
                if last {
                    if e.kind != b"blob" || !(e.mode == b"100644" || e.mode == b"100755") {
                        return Ok(None);
                    }
                } else if e.kind != b"tree" {
                    return Ok(None);
                } else {
                    tree = Some(String::from_utf8_lossy(&e.oid).into_owned());
                }
                pos
            }
            None if create => {
                entries.push(TreeEntry {
                    mode: if last {
                        b"100644".to_vec()
                    } else {
                        b"040000".to_vec()
                    },
                    kind: if last {
                        b"blob".to_vec()
                    } else {
                        b"tree".to_vec()
                    },
                    oid: Vec::new(),
                    name: part.to_vec(),
                });
                tree = None;
                entries.len() - 1
            }
            None => return Ok(None),
        };
        levels.push((entries, pos));
    }
    // Rewrite bottom-up: each level points at the new object below it.
    let mut new = blob;
    for (mut entries, pos) in levels.into_iter().rev() {
        entries[pos].oid = new;
        new = write_tree(runner, git_dir, &entries)
            .await?
            .as_str()
            .as_bytes()
            .to_vec();
    }
    ObjectId::parse(&new)
        .map(Some)
        .map_err(|_| GitError::Protocol("hash-object output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_object_has_git_s_modes_and_order() {
        let entry = |mode: &str, kind: &str, name: &str| TreeEntry {
            mode: mode.into(),
            kind: kind.into(),
            oid: "0123456789abcdef0123456789abcdef01234567".into(),
            name: name.into(),
        };
        let entries = [
            entry("040000", "tree", "a"),
            entry("100644", "blob", "a.txt"),
            entry("100755", "blob", "a-b"),
            entry("100644", "blob", "a0"),
        ];
        let tree = tree_object(&entries).unwrap();
        let id =
            b"\x01\x23\x45\x67\x89\xab\xcd\xef\x01\x23\x45\x67\x89\xab\xcd\xef\x01\x23\x45\x67";
        // A directory sorts as if its name ended with a slash.
        let mut expected = Vec::new();
        for name in ["100755 a-b", "100644 a.txt", "40000 a", "100644 a0"] {
            expected.extend_from_slice(name.as_bytes());
            expected.push(0);
            expected.extend_from_slice(id);
        }
        assert_eq!(tree, expected);

        let mut bad = entry("100644", "blob", "x");
        for oid in ["", "0123", "zz23456789abcdef0123456789abcdef01234567"] {
            bad.oid = oid.into();
            assert!(tree_object(std::slice::from_ref(&bad)).is_err(), "{oid}");
        }
    }

    const T: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    const P: &str = "1111111111111111111111111111111111111111";
    const Q: &str = "2222222222222222222222222222222222222222";

    fn oid(s: &str) -> ObjectId {
        ObjectId::parse(s).unwrap()
    }

    #[test]
    fn rewrite_keeps_headers_and_drops_signatures() {
        let raw = format!(
            "tree {T}\nparent {P}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n sig\n -----END PGP SIGNATURE-----\n\
             change-id {}\nx-unknown keep me\n\nmsg\n",
            "k".repeat(32)
        );
        let c = RawCommit::parse(raw.as_bytes()).unwrap();
        let r = rewrite(&c, &oid(T), &[oid(Q)], "M <m@x> 2 +0000", None);
        let text = String::from_utf8(r.to_bytes()).unwrap();
        assert_eq!(
            text,
            format!(
                "tree {T}\nparent {Q}\nauthor A <a@x> 1 +0000\ncommitter M <m@x> 2 +0000\n\
                 change-id {}\nx-unknown keep me\n\nmsg\n",
                "k".repeat(32)
            )
        );
    }

    #[test]
    fn rewrite_replaces_only_the_headers_git_reads() {
        // Git sees a root commit with an unknown header here.
        let raw = format!(
            "tree {T}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\
             parent {P}\ntree {P}\n\nmsg\n"
        );
        let c = RawCommit::parse(raw.as_bytes()).unwrap();
        let r = rewrite(&c, &oid(T), &[oid(Q)], "M <m@x> 2 +0000", None);
        assert_eq!(r.parents().collect::<Vec<_>>(), [Q.as_bytes()]);
        assert_eq!(
            String::from_utf8(r.to_bytes()).unwrap(),
            format!(
                "tree {T}\nparent {Q}\nauthor A <a@x> 1 +0000\ncommitter M <m@x> 2 +0000\n\
                 parent {P}\ntree {P}\n\nmsg\n"
            )
        );
    }

    #[test]
    fn rewrite_adds_the_change_id_after_the_committer() {
        let raw = format!(
            "tree {T}\nparent {P}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nmsg\n"
        );
        let c = RawCommit::parse(raw.as_bytes()).unwrap();
        let id = "z".repeat(32);
        let r = rewrite(&c, &oid(T), &[oid(Q)], "M <m@x> 2 +0000", Some(&id));
        assert_eq!(r.change_id(), Some(id.as_str()));
        let text = String::from_utf8(r.to_bytes()).unwrap();
        assert!(
            text.contains(&format!("committer M <m@x> 2 +0000\nchange-id {id}\n\nmsg")),
            "{text}"
        );
        // A root commit gains a parent before the author.
        let root = RawCommit::parse(format!(
            "tree {T}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n"
        ))
        .unwrap();
        let r = rewrite(&root, &oid(T), &[oid(Q)], "M <m@x> 2 +0000", None);
        assert!(
            String::from_utf8(r.to_bytes())
                .unwrap()
                .starts_with(&format!("tree {T}\nparent {Q}\nauthor"))
        );
    }

    #[test]
    fn new_commits() {
        let c = new_commit(
            &oid(T),
            &[oid(P), oid(Q)],
            "A <a@x> 1 +0000",
            "M <m@x> 2 +0000",
            None,
            "Merge !1: x\n\n",
        );
        assert_eq!(c.parents().count(), 2);
        assert!(c.to_bytes().ends_with(b"\n\nMerge !1: x\n"));
    }
}
