// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Push throughput: several Git clients push new commits to a real server
//! over smart HTTP for a while, and the report says how many pushes per
//! second the server took, and how long each push took.
//!
//! Settings: `SLATH_BENCH_PUSH_CLIENTS` (default 4),
//! `SLATH_BENCH_PUSH_SECONDS` (default 3), and `SLATH_BENCH_PUSH_REF_FORMAT`
//! (`files`, the default, or `reftable`).

use std::time::{Duration, Instant};

use serde_json::json;
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::{GitClient, TestServer};

use crate::{PW, environment, git_output, quantile, ran_on, setting, write_report};

/// One client: pushes a new commit to its own branch until `deadline`;
/// returns each push's duration in milliseconds, or why a push failed.
fn client(url: &str, n: u64, deadline: Instant) -> Result<Vec<f64>, String> {
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let branch = format!("bench/{n}");
    git.ok(w, &["init", "-q", "-b", &branch]);
    let mut times = Vec::new();
    let mut i = 0u64;
    while Instant::now() < deadline {
        i += 1;
        std::fs::write(w.join(format!("{n}.txt")), format!("{n} {i}\n")).unwrap();
        git.ok(w, &["add", "."]);
        git.ok(w, &["commit", "-q", "-m", &format!("push {i}")]);
        let start = Instant::now();
        let out = git
            .cmd(w)
            .args(["push", "-q", url, &branch])
            .output()
            .unwrap();
        let took = start.elapsed();
        if !out.status.success() {
            let at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default();
            return Err(format!(
                "push {i} of client {n} failed at {at}:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        times.push(took.as_secs_f64() * 1000.0);
    }
    Ok(times)
}

#[test]
fn conf_perf_04_push_throughput_is_measured() {
    let clients = setting("SLATH_BENCH_PUSH_CLIENTS", 4);
    let seconds = setting("SLATH_BENCH_PUSH_SECONDS", 3);
    let s = TestServer::start_with(&[]);
    s.create_user("alice", PW, false);
    let mut a = s.login("alice", PW);
    create_repo(&mut a, "alice", "bench", "private");
    let token = create_token(&mut a, "bench", &["repo:write"]);
    let url = format!(
        "http://git:{token}@{}/alice/bench.git",
        s.base().trim_start_matches("http://")
    );
    let repo = s.repo_path(&slath_tests::server::TestRepo {
        namespace: "alice",
        name: "bench",
    });
    let git = GitClient::new();
    let ref_format = std::env::var("SLATH_BENCH_PUSH_REF_FORMAT");
    let ref_format = ref_format.unwrap_or_else(|_| "files".to_owned());
    if ref_format != "files" {
        let format = format!("--ref-format={ref_format}");
        git.ok(&repo, &["refs", "migrate", &format]);
    }

    let started = Instant::now();
    let deadline = started + Duration::from_secs(seconds);
    let handles: Vec<_> = (0..clients)
        .map(|n| {
            let url = url.clone();
            std::thread::spawn(move || client(&url, n, deadline))
        })
        .collect();
    let mut times: Vec<f64> = Vec::new();
    for h in handles {
        match h.join().unwrap() {
            Ok(t) => times.extend(t),
            // The server's log says what Git's message doesn't.
            Err(why) => panic!("{why}\nserver log:\n{}", s.log()),
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    times.sort_by(f64::total_cmp);
    assert!(!times.is_empty(), "no push finished");
    let pushes = times.len();
    let per_second = pushes as f64 / elapsed;

    let mut report = environment(&git, &repo);
    let measured = json!({
        "schema": "slath-push-throughput/1",
        "ref_format": ref_format,
        "clients": clients,
        "seconds": elapsed,
        "pushes": pushes,
        "pushes_per_second": per_second,
        "latency_ms": {
            "p50": quantile(&times, 0.50),
            "p95": quantile(&times, 0.95),
            "p99": quantile(&times, 0.99),
        },
    });
    let measured = measured.as_object().unwrap().clone();
    let md = format!(
        "## Push throughput\n\n\
         **{per_second:.2} pushes per second** ({pushes} pushes by {clients} clients in {elapsed:.1} s)\n\n\
         | Push latency | ms |\n| --- | ---: |\n| p50 | {:.0} |\n| p95 | {:.0} |\n| p99 | {:.0} |\n\n{}",
        quantile(&times, 0.50),
        quantile(&times, 0.95),
        quantile(&times, 0.99),
        ran_on(&report, &format!("| Ref format | {ref_format} |\n")),
    );
    report.as_object_mut().unwrap().extend(measured);
    write_report("push-throughput", &report, &md);

    // Every push landed: each client's branch is where its last push left it.
    let refs = git_output(
        &git,
        &repo,
        &["for-each-ref", "--format=%(refname)", "refs/heads/bench/"],
    )
    .unwrap_or_default();
    assert_eq!(refs.lines().count() as u64, clients, "{refs}");
}
