// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workflows of a checkout, chosen and read as the server does it.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use slath_ci::start::{File, text};
use slath_workflow::yaml::MAX_BYTES;
use slath_workflow::{DIRECTORY, GITHUB_DIRECTORY, is_workflow_file, select};

/// Files by path; one that's too large has no content.
pub type Contents = BTreeMap<String, Option<Vec<u8>>>;

/// The workflows in the working tree. `with_github` is a setting of the
/// repository.
pub fn read(root: &Path, with_github: bool) -> Result<Vec<File>, String> {
    let mut contents = Contents::new();
    for directory in [DIRECTORY, GITHUB_DIRECTORY] {
        read_directory(root, directory, &mut contents)
            .map_err(|e| format!("can't read {}: {e}", root.join(directory).display()))?;
    }
    let files = choose(&contents, with_github);
    if files.is_empty() {
        let mut problem = format!("{} has no workflows in {DIRECTORY}", root.display());
        if !contents.is_empty() && !with_github {
            problem.push_str("; those in .github/workflows count with --with-github, if a setting of the repository allows them");
        }
        return Err(problem);
    }
    Ok(files)
}

/// The workflows among files.
pub fn choose(contents: &Contents, with_github: bool) -> Vec<File> {
    let found = select(contents.keys().map(String::as_str), with_github);
    let file = |found: slath_workflow::Found<'_>| File {
        path: found.path.to_owned(),
        blob: String::new(),
        text: match found.problem {
            Some(problem) => Err(problem),
            None => text(contents.get(found.path).cloned().flatten()),
        },
    };
    found.into_iter().map(file).collect()
}

fn read_directory(root: &Path, directory: &str, into: &mut Contents) -> std::io::Result<()> {
    let path = root.join(directory);
    if !path.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // A link would be one in the repository, too.
        if !is_workflow_file(&name) || !entry.file_type()?.is_file() {
            continue;
        }
        let mut content = Vec::new();
        let most = MAX_BYTES as u64 + 1;
        std::fs::File::open(entry.path())?
            .take(most)
            .read_to_end(&mut content)?;
        let content = (content.len() <= MAX_BYTES).then_some(content);
        into.insert(format!("{directory}/{name}"), content);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_20_the_same_files_count_as_on_the_server() {
        let root = tempfile::tempdir().unwrap();
        let read = |with_github| read(root.path(), with_github);
        let paths = |with_github| -> Vec<String> {
            let files = read(with_github).unwrap();
            files.into_iter().map(|file| file.path).collect()
        };
        assert!(
            read(true)
                .unwrap_err()
                .ends_with("has no workflows in .slath/workflows")
        );
        let github = root.path().join(".github/workflows");
        std::fs::create_dir_all(&github).unwrap();
        std::fs::write(github.join("b.yml"), "on: push").unwrap();
        assert!(read(false).unwrap_err().contains("--with-github"));
        assert_eq!(paths(true), [".github/workflows/b.yml"]);

        let own = root.path().join(".slath/workflows");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("a.yml"), "x".repeat(MAX_BYTES + 1)).unwrap();
        std::fs::write(own.join("README.md"), "x").unwrap();
        std::os::unix::fs::symlink("a.yml", own.join("link.yml")).unwrap();
        assert_eq!(paths(false), [".slath/workflows/a.yml"]);
        assert_eq!(
            paths(true),
            [".slath/workflows/a.yml", ".github/workflows/b.yml"]
        );
        let large = read(false).unwrap().remove(0).text.unwrap_err();
        assert!(large.contains("larger than"), "{large}");
    }
}
