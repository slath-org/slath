// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which files of a repository are its workflows.

use std::collections::BTreeMap;

/// Where a repository has its workflows.
pub const DIRECTORY: &str = ".slath/workflows";
/// Where GitHub looks for them. Read only if the repository's owner wants
/// it, so a mirror of a GitHub repository doesn't start running them.
pub const GITHUB_DIRECTORY: &str = ".github/workflows";
/// The most workflow files a repository may have.
pub const MAX_FILES: usize = 50;

/// Whether a file in [`DIRECTORY`] with this name is a workflow.
pub fn is_workflow_file(name: &str) -> bool {
    name.strip_suffix(".yml")
        .or_else(|| name.strip_suffix(".yaml"))
        .is_some_and(|stem| !stem.is_empty())
}

/// Picks the workflows among the paths of a commit, in the order of their
/// names. None of them counts if it isn't clear which are meant.
pub fn select<'p>(
    paths: impl IntoIterator<Item = &'p str>,
    with_github: bool,
) -> Result<Vec<&'p str>, String> {
    let mut found: BTreeMap<&str, &str> = BTreeMap::new();
    let mut twice = Vec::new();
    for path in paths {
        let Some((directory, name)) = path.rsplit_once('/') else {
            continue;
        };
        let is_read = directory == DIRECTORY || (with_github && directory == GITHUB_DIRECTORY);
        if is_read && is_workflow_file(name) && found.insert(name, path).is_some() {
            twice.push(format!("`{name}`"));
        }
    }
    if !twice.is_empty() {
        twice.sort();
        return Err(format!(
            "{DIRECTORY} and {GITHUB_DIRECTORY} both have {}; keep one, \
             or stop reading {GITHUB_DIRECTORY} in the repository's settings",
            twice.join(", ")
        ));
    }
    if found.len() > MAX_FILES {
        return Err(format!(
            "a repository can't have more than {MAX_FILES} workflows; this one has {}",
            found.len()
        ));
    }
    Ok(found.into_values().collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const PATHS: [&str; 7] = [
        ".github/workflows/release.yml",
        ".slath/workflows/ci.yml",
        ".slath/workflows/a.yaml",
        ".slath/workflows/README.md",
        ".slath/workflows/more/ci.yml",
        "docs/.slath/workflows/ci.yml",
        "ci.yml",
    ];

    #[test]
    fn workflows_are_yaml_files() {
        assert!(is_workflow_file("ci.yml") && is_workflow_file("a.b.yaml"));
        assert!(!is_workflow_file(".yml") && !is_workflow_file("README.md"));
    }

    #[test]
    fn conf_ci_11_github_workflows_are_read_only_if_wanted() {
        let own = [".slath/workflows/a.yaml", ".slath/workflows/ci.yml"];
        assert_eq!(select(PATHS, false).unwrap(), own);
        let all = select(PATHS, true).unwrap();
        assert_eq!(all, [own[0], own[1], ".github/workflows/release.yml"]);
    }

    #[test]
    fn conf_ci_11_the_same_name_in_both_directories_is_an_error() {
        let both = [".slath/workflows/ci.yml", ".github/workflows/ci.yml"];
        let error = select(both, true).unwrap_err();
        assert!(error.contains("both have `ci.yml`"), "{error}");
        assert_eq!(select(both, false).unwrap(), [both[0]]);
    }

    #[test]
    fn a_repository_has_a_limited_number_of_workflows() {
        let paths: Vec<_> = (0..=MAX_FILES)
            .map(|i| format!("{DIRECTORY}/{i}.yml"))
            .collect();
        let paths = || paths.iter().map(String::as_str);
        assert_eq!(select(paths().skip(1), false).unwrap().len(), MAX_FILES);
        assert!(select(paths(), false).unwrap_err().contains("has 51"));
    }
}
