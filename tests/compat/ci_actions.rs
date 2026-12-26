// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where CI jobs get the actions of other repositories from.

use std::path::Path;

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_runners::call;
use crate::ci_runs::commit;
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::{api, eventually, http_url};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\naction_sources = [\"bob\"]\n\
    [ci.actions]\n\"acme/other\" = \"alice/moved\"\n\
    [limits]\nci_task_wait = \"1s\"\n";

const ONE: &str = "on: push\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";

/// Makes a repository with an action, and returns its commit.
pub(crate) fn publish(
    w: &World,
    (who, name): (&str, &str),
    visibility: &str,
    dir: &Path,
) -> String {
    let git = GitClient::new();
    let (namespace, short) = name.split_once('/').unwrap();
    let body = json!({"namespace": namespace, "name": short, "visibility": visibility});
    let r =
        w.s.client()
            .api("POST", "/api/v1/repos", Some(who), Some(&body));
    assert_eq!(r.status, 201, "{}", r.body);
    let dir = dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git.ok(&dir, &["init", "-qb", "main"]);
    let steps = format!("runs: {{using: composite, steps: [{{run: echo I am {name}}}]}}");
    commit(&git, &dir, &[("action.yml", &steps)]);
    git.ok(
        &dir,
        &["push", "-q", &http_url(&w.s, who, name), "HEAD:main"],
    );
    git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn find_path(task: &Value) -> String {
    let id = task["id"].as_str().unwrap();
    format!("/api/runner/v1/tasks/{id}/actions/find")
}

/// Whether a commit can be fetched by its hash.
fn is_served(git: &GitClient, dir: &Path, url: &str, commit: &str) -> bool {
    let mut fetch = git.cmd(dir);
    let fetch = fetch.args(["fetch", "-q", "--depth=1", url, commit]);
    fetch.output().unwrap().status.success()
}

#[test]
fn conf_ci_07_actions_come_from_where_the_administrator_says() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let ask = |runner: &str, actions: &[(&str, &str)]| {
        let actions = actions.iter();
        let actions: Vec<Value> = actions
            .map(|(name, commit)| json!({"repository": name, "commit": commit}))
            .collect();
        let path = find_path(&task);
        call(&w.s, &path, Some(runner), &json!({ "actions": actions }))
    };
    let find = |name: &str, commit: &str| {
        let r = ask(&runner, &[(name, commit)]);
        assert_eq!(r.status, 200, "{}", r.body);
        let found = r.json()["actions"][0].clone();
        let text = |key: &str| found[key].as_str().map(str::to_owned);
        text("repository").unwrap_or_else(|| text("problem").unwrap())
    };
    let publish =
        |who: &str, name: &str, visibility: &str| publish(&w, (who, name), visibility, tmp.path());
    let mirrored = publish(&w.bob, "bob/tool", "internal");
    let hidden = publish(&w.bob, "bob/hidden", "private");
    let moved = publish(&w.alice, "alice/moved", "public");
    let same_name = publish(&w.alice, "alice/tool", "public");
    let elsewhere = publish(&w.carol, "carol/helper", "internal");

    assert_eq!(find("acme/tool", &mirrored), "bob/tool");
    assert_eq!(find("Acme/Other", &moved), "alice/moved");
    // A source has one with this name, but not this commit.
    assert_eq!(find("alice/tool", &same_name), "alice/tool");
    let r = ask(
        &runner,
        &[("acme/tool", &mirrored), ("alice/moved", &moved)],
    );
    let both = json!([{"repository": "bob/tool"}, {"repository": "alice/moved"}]);
    assert_eq!(r.json()["actions"], both);

    // What the job can't read is as if it weren't there.
    let missing = |name: &str| {
        format!(
            "This server has no repository for it that the job can read. If it's from GitHub, \
             an administrator can add it with `slath admin actions-mirror sync \
             https://github.com/{name}`."
        )
    };
    assert_eq!(find("bob/hidden", &hidden), missing("bob/hidden"));
    assert_eq!(find("bob/nothing", &hidden), missing("bob/nothing"));
    assert_eq!(find("carol/helper", &elsewhere), missing("carol/helper"));

    // The token gets it from there, and nothing else.
    let token = task["token"].as_str().unwrap();
    let dir = tmp.path().join("work");
    let gets =
        |name: &str, commit: &str| is_served(&git, &dir, &http_url(&w.s, token, name), commit);
    assert!(gets("bob/tool", &mirrored));
    assert!(!gets("bob/hidden", &hidden));
    assert!(!gets("carol/helper", &elsewhere));

    // Code from outside could show others what's internal.
    let trust = |trust: &str| {
        w.s.db
            .execute(&format!("UPDATE ci_jobs SET trust = '{trust}'"))
    };
    trust("external");
    assert_eq!(find("acme/tool", &mirrored), missing("acme/tool"));
    assert!(!gets("bob/tool", &mirrored));
    assert_eq!(find("acme/other", &moved), "alice/moved");
    trust("trusted");

    let other = register(&w, &json!({}));
    assert_eq!(ask(&other, &[("acme/tool", &mirrored)]).status, 404);
    let many = vec![("acme/tool", &*mirrored); 101];
    assert_eq!(ask(&runner, &many).status, 422);
}

/// Anybody can propose a commit, and Git then gives it to everybody who
/// knows its hash. It isn't the owner's for that.
#[test]
fn conf_ci_07_an_action_has_to_be_on_a_branch_or_tag() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), ONE);
    let task = next(&w.s, &runner);
    let find = |commit: &str| {
        let actions = json!({"actions": [{"repository": "alice/moved", "commit": commit}]});
        let path = find_path(&task);
        call(&w.s, &path, Some(&runner), &actions).json()["actions"][0].clone()
    };
    let here = json!({"repository": "alice/moved"});
    let first = publish(&w, (&w.alice, "alice/moved"), "public", tmp.path());
    assert_eq!(find(&first), here);

    let dir = tmp.path().join("alice/moved");
    let body = json!({"namespace": "bob", "name": "copy"});
    let r = api(&w.s, &w.bob, "POST", "/alice/moved/forks", Some(body));
    assert_eq!(r.status, 202, "{}", r.body);
    eventually(&w.s, "the fork isn't done", || {
        api(&w.s, &w.bob, "GET", "/bob/copy/fork", None).json()["state"] == "done"
    });
    let url = http_url(&w.s, &w.alice, "alice/moved");
    let make = |text: &str| {
        commit(&git, &dir, &[("action.yml", text)]);
        git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned()
    };
    let proposed = make("proposed");
    git.ok(
        &dir,
        &[
            "push",
            "-q",
            &http_url(&w.s, &w.bob, "bob/copy"),
            "HEAD:topic",
        ],
    );
    let body = json!({"title": "x", "source_repo": "bob/copy", "source_branch": "topic"});
    let r = api(
        &w.s,
        &w.bob,
        "POST",
        "/alice/moved/merge-requests",
        Some(body),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let other = tmp.path().join("work");
    eventually(&w.s, "the commit isn't in the repository", || {
        is_served(&git, &other, &url, &proposed)
    });
    let problem = |commit: &str| {
        let why = format!(
            "No branch or tag of `alice/moved` has the commit {}.",
            &commit[..12]
        );
        json!({ "problem": why })
    };
    assert_eq!(find(&proposed), problem(&proposed));
    let nowhere = "0123456789".repeat(4);
    assert_eq!(find(&nowhere), problem(&nowhere));

    // A tag is enough, also for a commit that no branch has.
    let released = make("released");
    git.ok(&dir, &["push", "-q", &url, "HEAD:refs/tags/v1"]);
    assert_eq!(find(&released), here);
}
