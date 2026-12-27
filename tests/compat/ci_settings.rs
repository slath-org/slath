// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a repository decides about CI.

use serde_json::json;
use slath_tests::server::GitClient;

use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::work_orders::{World, token};

const CI: &str = "on: [push, workflow_dispatch]\njobs: {a: {runs-on: x, steps: [{run: x}]}}\n";

const NIGHTLY: &str = "\
on: {schedule: [{cron: '30 4 * * *'}]}
jobs: {a: {runs-on: x, steps: [{run: x}]}}
";

#[test]
fn conf_ci_11_github_workflows_run_only_if_the_repository_wants_it() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let runs = || {
        settled(&w.s);
        w.s.db.query_one(
            "SELECT coalesce(string_agg(workflow_path || ' ' || state, ', '
                 ORDER BY number), '') FROM workflow_runs",
        )
    };
    let schedules = || {
        settled(&w.s);
        w.s.db
            .query_one("SELECT count(*)::text FROM workflow_schedules")
    };
    // As a mirror of a repository on GitHub has it.
    let files = [
        (".github/workflows/ci.yml", CI),
        (".github/workflows/nightly.yml", NIGHTLY),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!((runs().as_str(), schedules().as_str()), ("", "0"));
    let settings = w.api(&w.carol, "GET", "/ci/settings", None);
    let defaults = json!({
        "read_github_workflows": false, "trust_bot_runs": "never",
        "auto_approve_external_for": "none",
    });
    assert_eq!(settings.json(), defaults);

    let set = |who: &str, on: bool| {
        let body = json!({"read_github_workflows": on});
        w.api(who, "PATCH", "/ci/settings", Some(body))
    };
    let dave = token(&w.s, "dave", &["repo:write"]);
    for (who, status) in [(&w.bob, 403), (&w.agent, 403), (&dave, 404)] {
        assert_eq!(set(who, true).status, status);
    }
    let typo = Some(json!({"read_github_workflow": true}));
    let refused = w.api(&w.bob, "PATCH", "/ci/settings", typo.clone());
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert_eq!(w.api(&w.alice, "PATCH", "/ci/settings", typo).status, 422);
    for _ in 0..2 {
        let r = set(&w.alice, true);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["read_github_workflows"], true);
    }
    let audited = "SELECT count(*)::text FROM audit_events WHERE action = 'repo.ci_settings'";
    assert_eq!(
        w.s.db.query_one(audited),
        "1",
        "the second one changed nothing"
    );
    // Schedules count at once, other events from now on.
    assert_eq!((runs().as_str(), schedules().as_str()), ("", "1"));
    let r = w.api(&w.bob, "POST", "/runs", Some(json!({"workflow": "ci.yml"})));
    assert_eq!(r.status, 201, "{}", r.body);
    let first = ".github/workflows/ci.yml running";
    assert_eq!(runs(), first);

    // Of two with the same name it isn't clear which is meant. The others
    // go on.
    let files = [
        (".slath/workflows/ci.yml", CI),
        (".slath/workflows/more.yml", CI),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let mut all: Vec<_> = runs().split(", ").map(str::to_owned).collect();
    assert_eq!(all.remove(0), first);
    all.sort_unstable();
    let expected = [
        ".github/workflows/ci.yml error",
        ".slath/workflows/ci.yml error",
        ".slath/workflows/more.yml running",
    ];
    assert_eq!(all, expected);
    let why =
        w.s.db
            .query_one("SELECT DISTINCT error FROM workflow_runs WHERE state = 'error'");
    assert!(why.contains("both have `ci.yml`"), "{why}");

    assert_eq!(set(&w.alice, false).status, 200);
    assert_eq!(schedules(), "0");
}
