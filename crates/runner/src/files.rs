// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The files of a commit, straight from Git to where the steps run. With a
//! checkout on this machine first, each would be written twice, and removed
//! again.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::git::{Error, Run};
use crate::place::{Batch, Place};
use crate::wire::EntryKind;

/// What Git's index has: directories only if they are other repositories.
pub(crate) struct Files(Vec<File>);

struct File {
    kind: Kind,
    /// Of the content.
    id: String,
    path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// For a submodule, which stays empty.
    Directory,
    File {
        is_executable: bool,
    },
    Link,
}

impl Files {
    /// Those in the index of `tree`. Git has checked their paths.
    pub fn of(run: &Run<'_>, tree: &Path) -> Result<Self, Error> {
        let list = run.stream(tree, &["ls-files", "--stage", "-z"], &[], read_all)?;
        let files = parts(&list).map(|line| File::new(line).ok_or_else(unexpected));
        Ok(Self(files.collect::<Result<_, _>>()?))
    }

    /// Whether Git writes some other than they are in the repository: with
    /// other ends of lines, in another encoding, or with their ID in them.
    pub fn are_changed(&self, run: &Run<'_>, tree: &Path) -> Result<bool, Error> {
        let mut paths = self.0.iter().map(|file| file.path.as_path());
        if !paths.any(|path| path.ends_with(".gitattributes")) {
            return Ok(false);
        }
        let mut input = Vec::new();
        for file in &self.0 {
            input.extend(file.path.as_os_str().as_bytes());
            input.push(0);
        }
        let mut arguments = vec!["check-attr", "--cached", "--stdin", "-z"];
        arguments.extend(["eol", "ident", "working-tree-encoding"]);
        let found = run.stream(tree, &arguments, &input, read_all)?;
        // The path, the name, and the value.
        let mut values = parts(&found).skip(2).step_by(3);
        Ok(values.any(|value| ![b"unspecified".as_slice(), b"unset", b"lf"].contains(&value)))
    }

    /// Adds them to a directory where the steps run.
    pub fn write(
        mut self,
        run: &Run<'_>,
        tree: &Path,
        place: &Place,
        to: &str,
    ) -> Result<(), Error> {
        let directories = self.directories();
        // Links come last, so that nothing is written through one, also
        // where `A` and `a` are the same.
        self.0.sort_by_key(|file| file.kind);
        let has_content = |file: &&File| file.kind != Kind::Directory;
        let ids = self.0.iter().filter(has_content);
        let ids: String = ids.map(|file| format!("{}\n", file.id)).collect();
        let arguments = ["cat-file", "--batch", "--buffer"];
        run.stream(tree, &arguments, ids.as_bytes(), |from| {
            let mut from = BufReader::with_capacity(256 * 1024, from);
            place.fill(to, false, |batch| {
                for path in &directories {
                    batch.add(path, EntryKind::Directory)?;
                }
                let mut files = self.0.iter().filter(has_content);
                files.try_for_each(|file| file.write(&mut from, batch))
            })
        })
    }

    /// All of them, each after the one that it's in.
    fn directories(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        // Files in the same directory come one after the other.
        let mut last = Path::new("");
        for file in &self.0 {
            let parent = file.path.parent().unwrap_or(last);
            let first = all.len();
            let new = parent
                .ancestors()
                .take_while(|path| !last.starts_with(path));
            all.extend(new.map(Path::to_owned));
            all[first..].reverse();
            if file.kind == Kind::Directory {
                all.push(file.path.clone());
            }
            last = parent;
        }
        all
    }
}

impl File {
    /// From a line with the mode, the ID, the stage, and the path.
    fn new(line: &[u8]) -> Option<Self> {
        let at = line.iter().position(|b| *b == b'\t')?;
        let (start, path) = (std::str::from_utf8(&line[..at]).ok()?, &line[at + 1..]);
        let mut words = start.split(' ');
        let kind = match words.next()? {
            "100644" => Kind::File {
                is_executable: false,
            },
            "100755" => Kind::File {
                is_executable: true,
            },
            "120000" => Kind::Link,
            "160000" => Kind::Directory,
            _ => return None,
        };
        Some(Self {
            kind,
            id: words.next()?.to_owned(),
            path: OsString::from_vec(path.to_vec()).into(),
        })
    }

    /// Passes the content on, which comes after a line with the ID, the
    /// type, and the size, and before the end of a line.
    fn write(&self, from: &mut impl BufRead, batch: &mut Batch<'_>) -> Result<(), Error> {
        let mut line = String::new();
        from.take(200).read_line(&mut line)?;
        let start = format!("{} blob ", self.id);
        let size = line.trim_end().strip_prefix(&start);
        let size = size.and_then(|size| size.parse().ok());
        let mut content = from.take(size.ok_or_else(unexpected)?);
        if self.kind == Kind::Link {
            let mut to = Vec::new();
            content.read_to_end(&mut to)?;
            batch.link(&self.path, to)?;
        } else {
            let is_executable = self.kind
                == Kind::File {
                    is_executable: true,
                };
            batch.file(&self.path, is_executable, &mut content)?;
        }
        if content.limit() > 0 {
            return Err(unexpected());
        }
        from.read_exact(&mut [0])?;
        Ok(())
    }
}

fn read_all(from: &mut dyn Read) -> Result<Vec<u8>, Error> {
    let mut all = Vec::new();
    from.read_to_end(&mut all)?;
    Ok(all)
}

/// Each of them ends with a zero.
fn parts(all: &[u8]) -> impl Iterator<Item = &[u8]> {
    let all = all.strip_suffix(&[0]).unwrap_or(all);
    all.split(|b| *b == 0).filter(|_| !all.is_empty())
}

fn unexpected() -> Error {
    Error::Io(io::Error::other("Git says something else than expected"))
}
