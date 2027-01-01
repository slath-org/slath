// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Makes one file of what a cache is to have, and the other way around: a
//! tar archive, since it keeps links and permissions, compressed with
//! Zstandard. Like [`pack`](crate::pack), this runs where the steps do.

use std::fs::{File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest as _, Sha256};
use tar::{Archive, Builder, EntryType, Header};

use crate::pack::{Packed, Pattern, Walk, path_of};

/// It takes most of the size away. Higher ones cost more time than the
/// shorter way through the network saves.
const LEVEL: i32 = 1;

/// Where the archive has what's in the directory of the job, which can be
/// another one the next time.
const OF_JOB: &str = "job";

/// Where it has everything else.
const OF_MACHINE: &str = "machine";

/// Notes the size and the hash of what goes through.
struct Hashing<W> {
    to: W,
    hash: Sha256,
    size: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        let count = self.to.write(part)?;
        self.hash.update(&part[..count]);
        self.size += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// As many bytes of a file as its header says, even if something is still
/// writing to it. Otherwise nothing after it could be read.
struct Exactly {
    file: File,
    left: u64,
}

impl Read for Exactly {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let most = usize::try_from(self.left).map_or(to.len(), |left| left.min(to.len()));
        let count = self.file.read(&mut to[..most])?;
        if count == 0 && most > 0 {
            return Err(io::Error::other("it got shorter while it was read"));
        }
        self.left -= count as u64;
        Ok(count)
    }
}

/// Writes what the patterns name into an archive.
pub(crate) fn pack(root: &Path, patterns: &str, archive: &Path) -> Result<Packed, String> {
    let patterns = Pattern::all(patterns, &root.join("work"));
    let mut walk = Walk::new(&patterns);
    walk.as_it_is = true;
    let found = walk.all()?;
    let mut packed = Packed::default();
    if found.is_empty() {
        return Ok(packed);
    }
    let at = |path: &Path, e: &io::Error| format!("{}: {e}", path.display());
    let of_archive = |e: io::Error| at(archive, &e);
    let file = Hashing {
        to: File::create(archive).map_err(of_archive)?,
        hash: Sha256::new(),
        size: 0,
    };
    let writer = zstd::Encoder::new(file, LEVEL).map_err(of_archive)?;
    let mut builder = Builder::new(writer);
    for parts in found {
        let path = path_of(&parts);
        if path == archive {
            continue;
        }
        let is_file = add(&mut builder, &path, root).map_err(|e| at(&path, &e))?;
        packed.count += usize::from(is_file);
    }
    let writer = builder.into_inner().map_err(of_archive)?;
    let file = writer.finish().map_err(of_archive)?;
    let hash = file.hash.finalize();
    packed.sha256 = hash.iter().map(|b| format!("{b:02x}")).collect();
    packed.size = file.size;
    packed.path = archive.display().to_string();
    Ok(packed)
}

/// Whether it was a file, and not a directory or a link.
fn add(builder: &mut Builder<impl Write>, path: &Path, root: &Path) -> io::Result<bool> {
    let name = match path.strip_prefix(root) {
        Ok(rest) => Path::new(OF_JOB).join(rest),
        Err(_) => Path::new(OF_MACHINE).join(path.strip_prefix("/").unwrap_or(path)),
    };
    let about = path.symlink_metadata()?;
    let mut header = Header::new_gnu();
    header.set_metadata(&about);
    if about.is_symlink() {
        builder.append_link(&mut header, name, std::fs::read_link(path)?)?;
    } else if about.is_dir() {
        builder.append_data(&mut header, name, io::empty())?;
    } else {
        let content = Exactly {
            file: File::open(path)?,
            left: about.len(),
        };
        builder.append_data(&mut header, name, content)?;
    }
    Ok(about.is_file())
}

/// Puts everything back where it was, over what's there. Returns how many
/// files.
pub(crate) fn unpack(archive: &Path, root: &Path) -> Result<usize, String> {
    let file = File::open(archive).map_err(|e| e.to_string())?;
    let reader = zstd::Decoder::new(file).map_err(|e| e.to_string())?;
    let mut archive = Archive::new(reader);
    let mut count = 0;
    let mut directories = Vec::new();
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let name = entry.path().map_err(|e| e.to_string())?.into_owned();
        let path = place_of(&name, root);
        let path = path.ok_or_else(|| format!("`{}` can’t be unpacked", name.display()))?;
        let at = |e: io::Error| format!("{}: {e}", path.display());
        let kind = entry.header().entry_type();
        if kind == EntryType::Directory {
            std::fs::create_dir_all(&path).map_err(at)?;
            let mode = entry.header().mode().map_err(at)?;
            directories.push((path, mode & 0o7777));
            continue;
        }
        if !matches!(kind, EntryType::Regular | EntryType::Symlink) {
            return Err(format!("`{}` isn’t a file", name.display()));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(at)?;
        }
        entry.unpack(&path).map_err(at)?;
        count += usize::from(kind == EntryType::Regular);
    }
    // Some can't be written to, so this comes last, and the inner ones first.
    for (path, mode) in directories.into_iter().rev() {
        let at = |e: io::Error| format!("{}: {e}", path.display());
        let about = std::fs::metadata(&path).map_err(at)?;
        // One that somebody else owns is mostly right already.
        if about.permissions().mode() & 0o7777 != mode {
            std::fs::set_permissions(&path, Permissions::from_mode(mode)).map_err(at)?;
        }
    }
    Ok(count)
}

fn place_of(name: &Path, root: &Path) -> Option<PathBuf> {
    let mut parts = name.components();
    let mut path = match parts.next()? {
        Component::Normal(first) if first == OF_JOB => root.to_owned(),
        Component::Normal(first) if first == OF_MACHINE => PathBuf::from("/"),
        _ => return None,
    };
    for part in parts {
        match part {
            Component::Normal(part) => path.push(part),
            _ => return None,
        }
    }
    Some(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::time::{Duration, SystemTime};

    use super::*;

    fn put(path: &Path, content: &str, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn conf_ci_10_a_cache_comes_back_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        let (one, two) = (at("one"), at("two"));
        put(&one.join("home/.deps/bin/tool"), "tool", 0o755);
        put(&one.join("home/.deps/locked/a"), "a", 0o444);
        put(&one.join("home/.deps/skip/b"), "b", 0o644);
        put(&one.join("work/target/new"), "new", 0o644);
        put(&at("elsewhere/c"), "c", 0o644);
        std::fs::create_dir_all(one.join("home/.deps/empty")).unwrap();
        symlink("bin/tool", one.join("home/.deps/link")).unwrap();
        symlink("missing", one.join("home/.deps/nowhere")).unwrap();
        let locked = one.join("home/.deps/locked");
        std::fs::set_permissions(&locked, Permissions::from_mode(0o555)).unwrap();
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let new = File::options()
            .append(true)
            .open(one.join("work/target/new"));
        new.unwrap().set_modified(long_ago).unwrap();

        let patterns = format!(
            "{}/home/.deps\n!{}/home/.deps/skip\ntarget\n{}",
            one.display(),
            one.display(),
            at("elsewhere").display()
        );
        let archive = at("archive");
        let packed = pack(&one, &patterns, &archive).unwrap();
        assert_eq!(packed.count, 4);
        let content = std::fs::read(&archive).unwrap();
        assert_eq!(packed.size, content.len() as u64);
        let hash = Sha256::digest(&content);
        let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(packed.sha256, hash);

        // The job has another directory now, and something is there already.
        std::fs::remove_dir_all(at("elsewhere")).unwrap();
        put(&two.join("work/target/new"), "old", 0o600);
        symlink("else", two.join("work/link")).unwrap();
        std::fs::create_dir_all(two.join("home/.deps")).unwrap();
        symlink("else", two.join("home/.deps/link")).unwrap();
        assert_eq!(unpack(&archive, &two).unwrap(), 4);
        let read = |name: &str| std::fs::read_to_string(two.join(name)).unwrap();
        assert_eq!(read("home/.deps/link"), "tool");
        assert_eq!(read("work/target/new"), "new");
        assert_eq!(std::fs::read_to_string(at("elsewhere/c")).unwrap(), "c");
        let deps = two.join("home/.deps");
        assert_eq!(mode(&deps.join("bin/tool")), 0o755);
        let locked_again = deps.join("locked");
        assert_eq!(
            (mode(&locked_again), mode(&locked_again.join("a"))),
            (0o555, 0o444)
        );
        assert!(deps.join("empty").is_dir() && !deps.join("skip").exists());
        assert_eq!(
            deps.join("nowhere").read_link().unwrap(),
            Path::new("missing")
        );
        let new = std::fs::metadata(two.join("work/target/new")).unwrap();
        assert_eq!(new.modified().unwrap(), long_ago);
        for locked in [locked, locked_again] {
            std::fs::set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(pack(&one, "nothing", &archive).unwrap(), Packed::default());
    }

    #[test]
    fn a_damaged_archive_says_so() {
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        let long = "a".repeat(300_000);
        put(&at("work/a"), &long, 0o644);
        let archive = at("archive");
        pack(directory.path(), "a", &archive).unwrap();
        let mut content = std::fs::read(&archive).unwrap();
        content.truncate(content.len() - 10);
        std::fs::write(&archive, content).unwrap();
        assert!(unpack(&archive, &at("to")).is_err());
    }

    #[test]
    fn names_only_lead_where_they_say() {
        let root = Path::new("/slath");
        for (name, expected) in [
            ("job/work/a", Some("/slath/work/a")),
            ("machine/usr/lib", Some("/usr/lib")),
            ("job/../a", None),
            ("/job/a", None),
            ("other/a", None),
            ("", None),
        ] {
            let expected = expected.map(PathBuf::from);
            assert_eq!(place_of(Path::new(name), root), expected, "{name}");
        }
    }
}
