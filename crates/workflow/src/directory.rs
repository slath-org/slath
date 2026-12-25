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

/// A workflow file of a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found<'p> {
    pub path: &'p str,
    /// Why it can't be used, if that's clear without reading it.
    pub problem: Option<String>,
}

/// Picks the workflows among the paths of a commit, in the order of their
/// names. Of two with the same name neither counts, since it isn't clear
/// which is meant. After too many there's one more, which says so.
pub fn select<'p>(paths: impl IntoIterator<Item = &'p str>, with_github: bool) -> Vec<Found<'p>> {
    let mut found: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for path in paths {
        let Some((directory, name)) = path.rsplit_once('/') else {
            continue;
        };
        let is_read = directory == DIRECTORY || (with_github && directory == GITHUB_DIRECTORY);
        if is_read && is_workflow_file(name) {
            found.entry(name).or_default().push(path);
        }
    }
    let mut files: Vec<Found<'p>> = found
        .into_iter()
        .flat_map(|(name, paths)| {
            let problem = (paths.len() > 1).then(|| {
                format!(
                    "{DIRECTORY} and {GITHUB_DIRECTORY} both have `{name}`; keep one, or stop \
                     reading {GITHUB_DIRECTORY} in the repository's CI settings"
                )
            });
            paths.into_iter().map(move |path| Found {
                path,
                problem: problem.clone(),
            })
        })
        .collect();
    files.truncate(MAX_FILES + 1);
    if let Some(beyond) = files.get_mut(MAX_FILES) {
        beyond.problem = Some(format!(
            "a repository can't have more than {MAX_FILES} workflows"
        ));
    }
    files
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

    /// The paths, those with a problem in brackets.
    fn selected<'p>(paths: impl IntoIterator<Item = &'p str>, with_github: bool) -> Vec<String> {
        let shown = |file: Found<'_>| match file.problem {
            Some(_) => format!("({})", file.path),
            None => file.path.to_owned(),
        };
        select(paths, with_github).into_iter().map(shown).collect()
    }

    #[test]
    fn conf_ci_11_github_workflows_are_read_only_if_wanted() {
        let own = [".slath/workflows/a.yaml", ".slath/workflows/ci.yml"];
        assert_eq!(selected(PATHS, false), own);
        let all = [own[0], own[1], ".github/workflows/release.yml"];
        assert_eq!(selected(PATHS, true), all);
    }

    #[test]
    fn conf_ci_11_the_same_name_in_both_directories_is_an_error() {
        let paths = [
            ".slath/workflows/ci.yml",
            ".slath/workflows/a.yml",
            ".github/workflows/ci.yml",
        ];
        let neither = [
            ".slath/workflows/a.yml",
            "(.slath/workflows/ci.yml)",
            "(.github/workflows/ci.yml)",
        ];
        assert_eq!(selected(paths, true), neither);
        let problem = select(paths, true).remove(1).problem.unwrap();
        assert!(problem.contains("both have `ci.yml`"), "{problem}");
        assert_eq!(selected(paths, false), [paths[1], paths[0]]);
    }

    #[test]
    fn a_repository_has_a_limited_number_of_workflows() {
        let paths: Vec<_> = (100..=101 + MAX_FILES)
            .map(|i| format!("{DIRECTORY}/{i}.yml"))
            .collect();
        let paths = || paths.iter().map(String::as_str);
        let files = select(paths(), false);
        assert_eq!(files.len(), MAX_FILES + 1);
        let problems = files.iter().filter(|file| file.problem.is_some());
        assert_eq!(problems.count(), 1);
        let last = files.last().unwrap().problem.as_ref().unwrap();
        assert!(last.contains("more than 50"), "{last}");
    }
}
