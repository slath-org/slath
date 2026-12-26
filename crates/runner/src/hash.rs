// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `hashFiles`: one hash for all files that patterns name, for the keys of
//! caches.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

/// The hash of the files below a directory that match, or nothing if there
/// are none. A pattern with `!` in front takes files away again. Links
/// aren't followed.
pub fn hash_files(directory: &Path, patterns: &[String]) -> io::Result<String> {
    let start = format!("{}/", directory.display());
    let patterns: Vec<_> = patterns
        .iter()
        .flat_map(|text| text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (is_wanted, glob) = match line.strip_prefix('!') {
                Some(rest) => (false, rest.trim_start()),
                None => (true, line),
            };
            // `${{ github.workspace }}/…` means the same.
            let glob = glob.strip_prefix(&start).unwrap_or(glob);
            let parts = glob.split('/').filter(|part| !matches!(*part, "" | "."));
            (is_wanted, parts.collect::<Vec<_>>())
        })
        .collect();
    let mut all = Sha256::new();
    let mut has_any = false;
    each_file(directory, &mut Vec::new(), &mut |path, parts| {
        let last = patterns.iter().rev().find(|(_, glob)| matches(glob, parts));
        if last.is_some_and(|(is_wanted, _)| *is_wanted) {
            all.update(hash_file(path)?);
            has_any = true;
        }
        Ok(())
    })?;
    let hex = |hash: &[u8]| hash.iter().map(|b| format!("{b:02x}")).collect();
    Ok(if has_any {
        hex(&all.finalize())
    } else {
        String::new()
    })
}

pub(crate) fn hash_file(path: &Path) -> io::Result<impl AsRef<[u8]>> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut part = vec![0; 64 * 1024];
    loop {
        match file.read(&mut part)? {
            0 => return Ok(hash.finalize()),
            count => hash.update(&part[..count]),
        }
    }
}

type OnFile<'a> = dyn FnMut(&Path, &[String]) -> io::Result<()> + 'a;

/// All files in a fixed order, without those of Git.
fn each_file(directory: &Path, parts: &mut Vec<String>, found: &mut OnFile<'_>) -> io::Result<()> {
    let entries = std::fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    let mut entries: Vec<_> = entries.into_iter().map(|e| (e.file_name(), e)).collect();
    entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    for (name, entry) in entries {
        let kind = entry.file_type()?;
        if parts.is_empty() && name == ".git" {
            continue;
        }
        parts.push(name.to_string_lossy().into_owned());
        if kind.is_dir() {
            each_file(&entry.path(), parts, found)?;
        } else if kind.is_file() {
            found(&entry.path(), parts)?;
        }
        parts.pop();
    }
    Ok(())
}

/// Whether a pattern matches a file, or a directory that it's in. `**`
/// stands for any number of directories.
pub(crate) fn matches(glob: &[&str], path: &[String]) -> bool {
    // How many parts of the pattern may be done after each part of the path.
    let mut done = vec![false; glob.len() + 1];
    done[0] = true;
    let skip = |done: &mut Vec<bool>| {
        for (i, part) in glob.iter().enumerate() {
            if done[i] && *part == "**" {
                done[i + 1] = true;
            }
        }
    };
    skip(&mut done);
    for name in path {
        let mut next = vec![false; glob.len() + 1];
        for (i, part) in glob.iter().enumerate().filter(|(i, _)| done[*i]) {
            if *part == "**" {
                next[i] = true;
            } else if matches_name(part, name) {
                next[i + 1] = true;
            }
        }
        done = next;
        skip(&mut done);
        if done[glob.len()] && !glob.is_empty() {
            return true;
        }
    }
    false
}

/// `*` stands for any characters, and `?` for one.
pub(crate) fn matches_name(glob: &str, name: &str) -> bool {
    let (glob, name): (Vec<_>, Vec<_>) = (glob.chars().collect(), name.chars().collect());
    let (mut g, mut n) = (0, 0);
    // The last star, and where what it stands for ends.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if glob.get(g) == Some(&'*') {
            star = Some((g, n));
            g += 1;
        } else if glob.get(g).is_some_and(|c| *c == '?' || *c == name[n]) {
            (g, n) = (g + 1, n + 1);
        } else if let Some((at, end)) = star {
            star = Some((at, end + 1));
            (g, n) = (at + 1, end + 1);
        } else {
            return false;
        }
    }
    glob[g..].iter().all(|c| *c == '*')
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_10_patterns_name_files_as_on_github() {
        for (glob, path, expected) in [
            ("Cargo.lock", "Cargo.lock", true),
            ("Cargo.lock", "a/Cargo.lock", false),
            ("**/Cargo.lock", "Cargo.lock", true),
            ("**/Cargo.lock", "a/b/Cargo.lock", true),
            ("a/**/c", "a/c", true),
            ("a/**/c", "a/b/b/c", true),
            ("a/**/c", "b/c", false),
            ("**/a/**/*.rs", "x/a/y/z.rs", true),
            ("**/*.r?", "x/z.rs", true),
            ("*.rs", "x/z.rs", false),
            ("src", "src/a/b", true),
            ("src/*", "src/a/b", true),
            ("sr", "src/a", false),
            ("*a*b*c", "xaxbxbxc", true),
            ("*a*b*c", "xaxcxb", false),
            ("**", "a/b", true),
        ] {
            let glob: Vec<_> = glob.split('/').collect();
            let path: Vec<_> = path.split('/').map(str::to_owned).collect();
            assert_eq!(matches(&glob, &path), expected, "{glob:?} {path:?}");
        }
    }

    #[test]
    fn conf_ci_10_the_same_files_have_the_same_hash() {
        let directory = tempfile::tempdir().unwrap();
        let at = directory.path();
        let write = |name: &str, text: &str| {
            let path = at.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let hash = |patterns: &[&str]| {
            let patterns: Vec<_> = patterns.iter().map(|p| (*p).to_owned()).collect();
            hash_files(at, &patterns).unwrap()
        };
        write("a.lock", "1");
        write("b/c.lock", "2");
        write(".git/d.lock", "3");
        std::os::unix::fs::symlink("/etc/passwd", at.join("e.lock")).unwrap();
        // As GitHub computes it: the hash of the files' hashes.
        let one = |text: &str| Sha256::digest(text).to_vec();
        let both = Sha256::digest([one("1"), one("2")].concat());
        let hex: String = both.iter().map(|b| format!("{b:02x}")).collect();
        let whole = format!("{}/**/*.lock", at.display());
        for patterns in [
            &["**/*.lock"][..],
            &["a.lock", "b"],
            &["# all\n**\n!x"],
            &["./b/c.lock\n\n a.lock"],
            &[whole.as_str()],
        ] {
            assert_eq!(hash(patterns), hex, "{patterns:?}");
        }
        assert_eq!(hash(&["none"]), "");
        assert_eq!(hash(&["**", "!**"]), "");
        assert_eq!(hash(&["**", "!b"]), hash(&["a.lock"]));
        write("b/c.lock", "4");
        assert_ne!(hash(&["**"]), hex);
    }
}
