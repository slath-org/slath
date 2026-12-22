// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci`: working with workflows in a checkout, without a server
//! (schema: `docs/cli/ci-lint.schema.json`).

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use slath_workflow::{DIRECTORY, MAX_FILES, Options, Problem, Severity, is_workflow_file, parse};

use crate::output::{OutputFormat, fail, print_json};

struct File {
    path: PathBuf,
    text: String,
    problems: Vec<Problem>,
}

/// Checks workflow files; fails if one has an error.
pub fn lint(paths: &[PathBuf], output: OutputFormat) -> ExitCode {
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

fn check(path: PathBuf) -> Result<File, String> {
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let problems = parse(&text, &Options::default()).problems;
    Ok(File {
        path,
        text,
        problems,
    })
}

/// The files to check: those named, and the workflows of directories.
fn find(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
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
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let _ = writeln!(
        out,
        "{}: {}, {}",
        plural(files.len(), "file"),
        plural(count(files, Severity::Error), "error"),
        plural(count(files, Severity::Warning), "warning"),
    );
    out
}

/// The text without characters that control a terminal.
fn printable(text: &str) -> String {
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
        let report = report(&[check(path.clone()).unwrap()]);
        let start = format!("{}:7:16: error: `run` can't contain", path.display());
        assert!(report.starts_with(&start), "{report}");
        let excerpt = "\n  7 |           echo ${{ github.ref }}\n    |                ^\n";
        assert!(report.contains(excerpt), "{report}");
        assert!(
            report.ends_with("\n1 file: 1 error, 0 warnings\n"),
            "{report}"
        );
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
        assert!(check(directory.path().join("missing.yml")).is_err());
    }
}
