// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci`: working with workflows in a checkout, without a server
//! (schema: `docs/cli/ci-lint.schema.json`).

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use slath_workflow::{
    DIRECTORY, GITHUB_DIRECTORY, MAX_FILES, Options, Problem, Severity, fix, is_workflow_file,
    parse,
};

use crate::output::{OutputFormat, fail, print_json};

struct File {
    path: PathBuf,
    text: String,
    problems: Vec<Problem>,
    /// How many expressions were moved out of scripts.
    fixed: usize,
}

/// Checks workflow files, after fixing them if asked to; fails if one has
/// an error.
pub fn lint(paths: &[PathBuf], fix: bool, output: OutputFormat) -> ExitCode {
    let check = |path| check(path, fix);
    let checked: Result<Vec<File>, String> =
        find(paths).and_then(|paths| paths.into_iter().map(check).collect());
    let files = match checked {
        Ok(files) => files,
        Err(message) => return fail(output, &message),
    };
    let ok = count(&files, Severity::Error) == 0;
    match output {
        OutputFormat::Text => print!("{}", report(&files)),
        OutputFormat::Json => print_json(&json!({"ok": ok, "files": as_json(&files)})),
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn check(path: PathBuf, fixing: bool) -> Result<File, String> {
    let mut text = std::fs::read_to_string(&path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut fixed = 0;
    if fixing {
        let result = fix(&text);
        if result.count > 0 {
            std::fs::write(&path, &result.text)
                .map_err(|e| format!("can't write {}: {e}", path.display()))?;
            (text, fixed) = (result.text, result.count);
        }
    }
    let parsed = parse(&text, &Options::default());
    let mut problems = parsed.problems;
    let is_githubs = path.parent().is_some_and(|d| d.ends_with(GITHUB_DIRECTORY));
    if let Some(workflow) = parsed.workflow.filter(|_| is_githubs) {
        problems.extend(workflow.unknown_to_github());
        problems.sort_by_key(|problem| problem.at);
    }
    Ok(File {
        path,
        text,
        problems,
        fixed,
    })
}

/// The files to check: those named, and the workflows of directories.
pub fn find(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        if !Path::new(DIRECTORY).is_dir() {
            return Err(format!(
                "there's no {DIRECTORY} here; name the files or directories to check, \
                 such as .github/workflows"
            ));
        }
        return in_directory(Path::new(DIRECTORY));
    }
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            files.extend(in_directory(path)?);
        } else {
            files.push(path.clone());
        }
    }
    Ok(files)
}

fn in_directory(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let unreadable = |e| format!("can't read {}: {e}", directory.display());
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        if is_workflow_file(&entry.file_name().to_string_lossy()) {
            files.push(entry.path());
        }
    }
    if files.is_empty() {
        let directory = directory.display();
        return Err(format!("{directory} has no workflows (*.yml, *.yaml)"));
    }
    if files.len() > MAX_FILES {
        let directory = directory.display();
        return Err(format!("{directory} has more than {MAX_FILES} workflows"));
    }
    files.sort();
    Ok(files)
}

fn count(files: &[File], severity: Severity) -> usize {
    let problems = files.iter().flat_map(|file| &file.problems);
    problems.filter(|p| p.severity == severity).count()
}

/// Each problem with its line of the file, then a summary.
fn report(files: &[File]) -> String {
    let mut out = String::new();
    for file in files {
        for problem in &file.problems {
            let _ = writeln!(out, "{}:{problem}", printable(&file.path.to_string_lossy()));
            let line = file.text.lines().nth(problem.at.line - 1);
            if let Some(line) = line.filter(|line| !line.trim().is_empty()) {
                let number = problem.at.line.to_string();
                let margin = " ".repeat(number.len());
                // Tabs stay, so the marker stands where the terminal puts
                // the character.
                let before: String = line
                    .chars()
                    .take(problem.at.column - 1)
                    .map(|c| if c == '\t' { c } else { ' ' })
                    .collect();
                let _ = writeln!(out, "  {number} | {}", printable(line));
                let _ = writeln!(out, "  {margin} | {before}^\n");
            }
        }
    }
    for file in files.iter().filter(|file| file.fixed > 0) {
        let _ = writeln!(
            out,
            "{}: moved {} from scripts to variables",
            printable(&file.path.to_string_lossy()),
            plural(file.fixed, "expression"),
        );
    }
    let _ = writeln!(
        out,
        "{}: {}, {}",
        plural(files.len(), "file"),
        plural(count(files, Severity::Error), "error"),
        plural(count(files, Severity::Warning), "warning"),
    );
    out
}

/// `1 file`, `2 files`
pub fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The text without characters that control a terminal.
pub fn printable(text: &str) -> String {
    text.replace(|c: char| c.is_control() && c != '\t', "\u{fffd}")
}

fn as_json(files: &[File]) -> Vec<serde_json::Value> {
    let problem = |problem: &Problem| {
        json!({
            "line": problem.at.line,
            "column": problem.at.column,
            "severity": match problem.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            },
            "message": problem.message,
        })
    };
    files
        .iter()
        .map(|file| {
            json!({
                "path": file.path.to_string_lossy(),
                "fixed": file.fixed,
                "problems": file.problems.iter().map(problem).collect::<Vec<_>>(),
            })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_is_shown_in_its_line() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ci.yml");
        let text = "on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - run: |\n          \
                    echo ${{ github.ref }}\n";
        std::fs::write(&path, text).unwrap();
        std::fs::write(directory.path().join("README.md"), "no workflow").unwrap();
        let files = find(&[directory.path().to_owned()]).unwrap();
        assert_eq!(files, std::slice::from_ref(&path));
        let report = report(&[check(path.clone(), false).unwrap()]);
        let start = format!("{}:7:16: error: `run` can’t contain", path.display());
        assert!(report.starts_with(&start), "{report}");
        let excerpt = "\n  7 |           echo ${{ github.ref }}\n    |                ^\n";
        assert!(report.contains(excerpt), "{report}");
        assert!(
            report.ends_with("\n1 file: 1 error, 0 warnings\n"),
            "{report}"
        );
    }

    #[test]
    fn conf_ci_07_fix_changes_the_file_and_says_so() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ci.yml");
        let text = "on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      \
                    - run: echo ${{ github.ref }}\n";
        std::fs::write(&path, text).unwrap();
        let file = check(path.clone(), true).unwrap();
        assert_eq!((file.problems.len(), file.fixed), (0, 1));
        let fixed = std::fs::read_to_string(&path).unwrap();
        assert!(fixed.contains("run: echo ${RUN_REF}\n"), "{fixed}");
        let report = report(&[file]);
        let moved = "ci.yml: moved 1 expression from scripts to variables\n\
                     1 file: 0 errors, 0 warnings\n";
        assert!(report.ends_with(moved), "{report}");
        // Nothing left to do.
        assert_eq!(check(path, true).unwrap().fixed, 0);
    }

    #[test]
    fn conf_ci_14_a_file_for_github_has_no_keys_of_slath() {
        let checkout = tempfile::tempdir().unwrap();
        let text = "on: pull_request\njobs:\n  a:\n    runs-on: x\n    \
                    fails-without-change: true\n    steps: [{run: make test}]\n";
        let problems = |directory: &str| {
            let directory = checkout.path().join(directory);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("ci.yml"), text).unwrap();
            check(directory.join("ci.yml"), false).unwrap().problems
        };
        assert_eq!(problems(DIRECTORY), []);
        let githubs = problems(GITHUB_DIRECTORY);
        assert_eq!((githubs.len(), githubs[0].at.line), (1, 5));
        assert_eq!(githubs[0].severity, Severity::Warning);
    }

    #[test]
    fn a_file_cannot_control_the_terminal() {
        assert_eq!(printable("a\u{1b}[2J\tb"), "a\u{fffd}[2J\tb");
    }

    #[test]
    fn a_directory_without_workflows_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let error = find(&[directory.path().to_owned()]).unwrap_err();
        assert!(error.contains("has no workflows"), "{error}");
        assert!(check(directory.path().join("missing.yml"), false).is_err());
    }
}
