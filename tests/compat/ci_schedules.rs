// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI workflows on a schedule. No runner takes the jobs here.

use std::time::{Duration, Instant};

use serde_json::json;
use slath_tests::server::GitClient;

use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const NIGHTLY: &str = "\
name: Nightly
on: {schedule: [{cron: '30  4 * * *'}, {cron: '0 0 1 * *'}, {cron: '0 0 30 2 *'}]}
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

const FILE: &str = ".slath/workflows/nightly.yml";

/// The schedules as path and time, after all triggers have been worked on.
fn schedules(w: &World) -> String {
    settled(&w.s);
    w.s.db.query_one(
        "SELECT coalesce(string_agg(workflow_path || ' ' || cron, E'\\n' ORDER BY cron), '')
         FROM workflow_schedules WHERE next_at > now()",
    )
}

/// Makes the time of all schedules have come, several times over, and
/// returns the runs after that.
fn runs_when_due(w: &World) -> Vec<String> {
    w.s.db
        .execute("UPDATE workflow_schedules SET next_at = now() - interval '3 days'");
    let start = Instant::now();
    let due = "SELECT count(*)::text FROM workflow_schedules WHERE next_at <= now()";
    while w.s.db.query_one(due) != "0" {
        assert!(start.elapsed() < Duration::from_secs(30), "nothing started");
        std::thread::sleep(Duration::from_millis(100));
    }
    settled(&w.s);
    let runs = w.s.db.query_one(
        "SELECT coalesce(string_agg(concat_ws(' ', workflow_name, event, trust, state,
             contexts->'github'->'event'->>'schedule'), E'\\n' ORDER BY number), '')
         FROM workflow_runs WHERE event = 'schedule'",
    );
    runs.lines().map(str::to_owned).collect()
}

#[test]
fn conf_ci_01_schedule_starts_the_default_branch_when_it_is_time() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("README", "x")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    // Only the default branch counts.
    let once = NIGHTLY.replace("{cron: '0 0 1 * *'}, ", "");
    commit(&git, &dir, &[(FILE, &once)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    assert_eq!(schedules(&w), "");
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(schedules(&w), format!("{FILE} 30 4 * * *"));

    let first = "Nightly schedule trusted running 30 4 * * *";
    assert_eq!(runs_when_due(&w), [first]);
    let run = w.api(&w.carol, "GET", "/runs/1", None).json();
    let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(
        (&run["commit_oid"], &run["ref"], &run["actor"]),
        (&json!(head), &json!("refs/heads/main"), &json!(null))
    );
    // It hasn't finished, so the next one would only pile up behind it.
    assert_eq!(runs_when_due(&w), [first]);
    let r = w.api(&w.bob, "POST", "/runs/1/cancel", None);
    assert!(r.status < 300, "{}", r.body);
    let cancelled = first.replace("running", "cancelled");
    assert_eq!(runs_when_due(&w), [cancelled.as_str(), first]);

    // An archived repository runs nothing.
    let archive = |archived: bool| {
        let r = w.api(&w.alice, "PATCH", "", Some(json!({"archived": archived})));
        assert!(r.status < 300, "{}", r.body);
    };
    let r = w.api(&w.bob, "POST", "/runs/2/cancel", None);
    assert!(r.status < 300, "{}", r.body);
    archive(true);
    assert_eq!(runs_when_due(&w).len(), 2);
    archive(false);

    // The schedules are those of the files, whatever becomes of them.
    commit(&git, &dir, &[(FILE, NIGHTLY)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let both = format!("{FILE} 0 0 1 * *\n{FILE} 30 4 * * *");
    assert_eq!(schedules(&w), both);
    let r = w.api(
        &w.alice,
        "PATCH",
        "",
        Some(json!({"default_branch": "topic"})),
    );
    assert!(r.status < 300, "{}", r.body);
    assert_eq!(schedules(&w), format!("{FILE} 30 4 * * *"));
    git.ok(&dir, &["rm", "-q", FILE]);
    git.ok(&dir, &["commit", "-qm", "Remove it"]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    assert_eq!(schedules(&w), "");
}

#[test]
fn conf_ci_08_schedule_of_a_bots_code_waits_for_approval() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[(FILE, NIGHTLY)]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    commit(&git, &dir, &[("Makefile", "x")]);
    let of_agent = http_url(&w.s, &w.agent, "alice/demo");
    git.ok(&dir, &["push", "-q", &of_agent, "HEAD:main"]);
    settled(&w.s);
    w.s.db
        .execute("DELETE FROM workflow_schedules WHERE cron <> '30 4 * * *'");
    let external = "Nightly schedule external awaiting_approval 30 4 * * *";
    assert_eq!(runs_when_due(&w), [external]);
    assert_eq!(
        runs_when_due(&w),
        [external],
        "one for each commit is enough"
    );
    // It doesn't hold up what a person pushes.
    commit(&git, &dir, &[("a.txt", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    w.s.db
        .execute("DELETE FROM workflow_schedules WHERE cron <> '30 4 * * *'");
    let trusted = "Nightly schedule trusted running 30 4 * * *";
    assert_eq!(runs_when_due(&w), [external, trusted]);
}
