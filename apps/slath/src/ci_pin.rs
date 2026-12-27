// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci pin`: writes the commits of actions into the workflows of a
//! checkout (schema: `docs/cli/ci-pin.schema.json`).

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use slath_git::{GitError, Runner, RunnerConfig, remote};
use slath_workflow::{Movable, movable, pin};
use tokio::task::JoinSet;
use url::Url;

use crate::ci::{find, plural, printable};
use crate::output::{OutputFormat, fail, print_json, runtime};

/// The commit of each action, or why there's none.
type Commits = BTreeMap<Movable, Result<String, String>>;

/// Pins every action whose repository, below `from`, has the tag or branch
/// that a workflow names; fails if one is left.
pub fn run(from: &str, paths: &[PathBuf], output: OutputFormat) -> ExitCode {
    match pin_files(from, paths) {
        Ok((files, commits)) => {
            let ok = commits.values().all(Result::is_ok);
            match output {
                OutputFormat::Text => print!("{}", report(&files, &commits)),
                OutputFormat::Json => print_json(&as_json(&files, &commits)),
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(message) => fail(output, &message),
    }
}

/// Each file with how many places changed in it, and what was looked up.
fn pin_files(from: &str, paths: &[PathBuf]) -> Result<(Vec<(PathBuf, usize)>, Commits), String> {
    let from = base(from)?;
    let read = |path: PathBuf| match std::fs::read_to_string(&path) {
        Ok(text) => Ok((path, text)),
        Err(e) => Err(format!("can't read {}: {e}", path.display())),
    };
    let files: Vec<_> = find(paths)?
        .into_iter()
        .map(read)
        .collect::<Result<_, _>>()?;
    let actions = files.iter().flat_map(|(_, text)| movable(text));
    let actions: std::collections::BTreeSet<_> = actions.collect();
    let commits = if actions.is_empty() {
        Commits::new()
    } else {
        runtime()?.block_on(look_up(&from, actions))?
    };
    let mut changed = Vec::new();
    for (path, text) in files {
        let known = |action: &Movable| commits.get(action)?.clone().ok();
        let pinned = pin(&text, known);
        if pinned.count > 0 {
            std::fs::write(&path, &pinned.text)
                .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        }
        changed.push((path, pinned.count));
    }
    Ok((changed, commits))
}

/// Where the actions are, without a slash at the end. Whoever can change
/// the answer decides which code runs, so it has to be HTTPS, except on
/// this machine.
fn base(from: &str) -> Result<String, String> {
    let url = Url::parse(from).map_err(|e| format!("--from isn't an address: {e}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("--from can't contain a user name or password".into());
    }
    let is_local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && is_local) {
        return Err(format!("--from {from}: use an https:// address"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(format!("--from {from}: name only a server and a path"));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

async fn look_up(
    from: &str,
    actions: impl IntoIterator<Item = Movable>,
) -> Result<Commits, String> {
    let runner = git()?.ok_or("this needs Git, which isn't installed")?;
    // The runner limits how many run at once.
    let mut running = JoinSet::new();
    for action in actions {
        let (runner, url) = (runner.clone(), format!("{from}/{}", action.repository));
        running.spawn(async move {
            let commit = match remote::commit_of(&runner, &url, &action.version).await {
                Ok(Some(commit)) => Ok(commit.to_string()),
                Ok(None) => Err(format!("{url} has no such tag or branch")),
                Err(e) => Err(format!("can't read {url}: {}", reason(&e))),
            };
            (action, commit)
        });
    }
    let mut commits = Commits::new();
    while let Some(found) = running.join_next().await {
        commits.extend(found.map(Some).map_err(|e| e.to_string())?);
    }
    Ok(commits)
}

/// The Git of the person who runs the command, if there's one.
pub fn git() -> Result<Option<Runner>, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut found = std::env::split_paths(&path).map(|directory| directory.join("git"));
    let Some(git) = found.find(|git| git.is_absolute() && git.is_file()) else {
        return Ok(None);
    };
    // Nothing is written there; it's where a person's own settings are.
    let home = std::env::home_dir().filter(|home| home.is_absolute() && home.is_dir());
    let home = home.unwrap_or_else(|| "/".into());
    let runner = Runner::new(RunnerConfig::new(git, home));
    runner.map(Some).map_err(|e| e.to_string())
}

/// What Git said, for the person who ran the command.
pub fn reason(error: &GitError) -> String {
    let GitError::Failed { stderr, .. } = error else {
        return error.to_string();
    };
    let said = String::from_utf8_lossy(stderr);
    if said.contains("terminal prompts disabled") {
        return "it doesn't exist or needs signing in".into();
    }
    let line = said.lines().rev().find(|line| !line.trim().is_empty());
    line.map_or_else(|| error.to_string(), str::to_owned)
}

fn report(files: &[(PathBuf, usize)], commits: &Commits) -> String {
    let mut out = String::new();
    for (action, commit) in commits {
        let name = printable(&format!("{}@{}", action.repository, action.version));
        let _ = match commit {
            Ok(commit) => writeln!(out, "{name} is {commit}"),
            Err(problem) => writeln!(out, "error: {name}: {}", printable(problem)),
        };
    }
    let changed = files.iter().filter(|(_, count)| *count > 0);
    for (path, count) in changed {
        let path = printable(&path.to_string_lossy());
        let _ = writeln!(out, "{path}: pinned {}", plural(*count, "action"));
    }
    if commits.is_empty() {
        out.push_str("nothing to pin\n");
    }
    out
}

fn as_json(files: &[(PathBuf, usize)], commits: &Commits) -> serde_json::Value {
    let file = |(path, count): &(PathBuf, usize)| {
        let path: &Path = path;
        json!({"path": path.to_string_lossy(), "pinned": count})
    };
    let action = |(action, commit): (&Movable, &Result<String, String>)| {
        json!({
            "repository": action.repository,
            "version": action.version,
            "commit": commit.as_ref().ok(),
            "error": commit.as_ref().err(),
        })
    };
    json!({
        "ok": commits.values().all(Result::is_ok),
        "files": files.iter().map(file).collect::<Vec<_>>(),
        "actions": commits.iter().map(action).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_07_pin_asks_only_over_https() {
        assert_eq!(base("https://a.example/").unwrap(), "https://a.example");
        assert_eq!(base("https://a.example/x/").unwrap(), "https://a.example/x");
        assert!(base("http://localhost:3000").is_ok());
        for from in [
            "http://a.example",
            "file:///tmp",
            "ssh://git@a.example",
            "a.example",
            "https://me:secret@a.example",
            "http://me:secret@a.example",
            "//me:secret@a.example",
            "https://a.example/?x=1",
        ] {
            let error = base(from).unwrap_err();
            assert!(!error.contains("secret"), "{error}");
        }
    }
}
