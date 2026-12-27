// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Benchmarks with a real server. The regular test suite runs them briefly
//! so they keep working; the recipes in the `justfile` run them longer
//! against a release build (`SLATH_BIN`). None has a threshold: the reports
//! in `target/perf-report/` say what was measured, and on what hardware.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod ci;
mod push;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::server::{GitClient, git_bin, slath_bin};

const PW: &str = "correct horse battery staple";

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

fn report_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/perf-report")
}

/// The first line of `path` that starts with `key`, after its colon.
fn proc_field(path: &str, key: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_owned())
}

fn hardware() -> serde_json::Value {
    let memory_kib: Option<u64> = proc_field("/proc/meminfo", "MemTotal")
        .and_then(|v| v.trim_end_matches("kB").trim().parse().ok());
    json!({
        "cpu": proc_field("/proc/cpuinfo", "model name"),
        "logical_cpus": std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
        "memory_mib": memory_kib.map(|k| k / 1024),
        "kernel": std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|s| s.trim().to_owned()),
    })
}

fn git_output(git: &GitClient, cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git.cmd(cwd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The type of the file system that holds `path`: syncing to one in memory
/// costs nothing, so its numbers say little about a disk.
fn file_system(path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let mounts = std::fs::read_to_string("/proc/self/mounts").ok()?;
    let mounts = mounts.lines().filter_map(|line| {
        let mut fields = line.split(' ').skip(1);
        Some((fields.next()?, fields.next()?))
    });
    mounts
        .filter(|(at, _)| path.starts_with(at))
        .max_by_key(|(at, _)| at.len())
        .map(|(_, kind)| kind.to_owned())
}

/// The value at quantile `q` of sorted `v`.
fn quantile(v: &[f64], q: f64) -> f64 {
    let i = ((v.len() as f64 - 1.0) * q).round() as usize;
    v.get(i).copied().unwrap_or(0.0)
}

/// What ran, and on what.
fn environment(git: &GitClient, at: &Path) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    json!({
        "slath": {
            "version": env!("CARGO_PKG_VERSION"),
            "commit": git_output(git, &root, &["rev-parse", "HEAD"]),
            "binary": slath_bin().display().to_string(),
        },
        "git": git_output(git, &root, &["version"]),
        "git_binary": git_bin().display().to_string(),
        "hardware": hardware(),
        "file_system": file_system(at),
    })
}

/// The rows of a Markdown table about it; `more` come before Git's.
fn ran_on(environment: &Value, more: &str) -> String {
    let text = |path: &str| {
        let value = environment.pointer(path).and_then(Value::as_str);
        value.unwrap_or("unknown").to_owned()
    };
    let hw = &environment["hardware"];
    format!(
        "| Ran on | |\n| --- | --- |\n| CPU | {} |\n| Logical CPUs | {} |\n| Memory | {} MiB |\n\
         | Kernel | {} |\n| File system | {} |\n{more}| Git | {} |\n| Slath | {} ({}) |\n",
        text("/hardware/cpu"),
        hw["logical_cpus"],
        hw["memory_mib"],
        text("/hardware/kernel"),
        text("/file_system"),
        text("/git"),
        text("/slath/version"),
        text("/slath/commit"),
    )
}

/// Writes `<name>.json` and `<name>.md`, and shows the latter.
fn write_report(name: &str, report: &Value, markdown: &str) {
    let dir = report_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let json = serde_json::to_string_pretty(report).unwrap();
    std::fs::write(dir.join(format!("{name}.json")), json).unwrap();
    std::fs::write(dir.join(format!("{name}.md")), markdown).unwrap();
    eprintln!("{markdown}");
}
