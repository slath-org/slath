// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Checks that don't run: a rule can accept that a check it requires was
//! skipped, and Slath's own CI says what it skips.

use serde_json::{Value, json};
use slath_tests::http::{create_token, submit};
use slath_tests::server::{GitClient, PASSWORD, TestServer};

use crate::ci_runs::{CONFIG, clone, commit, end_jobs, settled};
use crate::fork_merge_requests::{api, http_url, token};
use crate::tiers::open;

/// bob's merge request in alice/demo, alice's rules for main, and reports
/// by alice and by bob.
struct World {
    s: TestServer,
    alice: String,
    bob: String,
    head: String,
}

impl World {
    fn start() -> Self {
        let s = TestServer::start();
        s.create_user("bob", PASSWORD, false);
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        let (alice, bob) = (token(&s, "alice"), token(&s, "bob"));
        let w = Self {
            head: String::new(),
            s,
            alice,
            bob,
        };
        w.ok("PUT", "/collaborators/bob", json!({"role": "write"}));
        let d = dir.path();
        git.ok(d, &["init", "-q", "-b", "main"]);
        let url = http_url(&w.s, &w.alice, "alice/demo");
        git.ok(d, &["commit", "-q", "--allow-empty", "-m", "start"]);
        git.ok(d, &["push", "-q", &url, "main"]);
        git.ok(d, &["commit", "-q", "--allow-empty", "-m", "topic"]);
        git.ok(d, &["push", "-q", &url, "HEAD:topic"]);
        let head = git.ok(d, &["rev-parse", "HEAD"]).trim().to_owned();
        open(&w.s, &w.bob, "topic");
        Self { head, ..w }
    }

    fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let r = api(
            &self.s,
            &self.alice,
            method,
            &format!("/alice/demo{path}"),
            Some(body),
        );
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        if r.body.is_empty() {
            Value::Null
        } else {
            r.json()
        }
    }

    fn ok_get(&self, path: &str) -> Value {
        api(
            &self.s,
            &self.alice,
            "GET",
            &format!("/alice/demo{path}"),
            None,
        )
        .json()
    }

    /// A rule that requires ci/web, and accepts it skipped if `skipped_ok`.
    fn rule(&self, pattern: &str, skipped_ok: bool, more: &Value) {
        let mut rule = json!({"pattern": pattern, "required_approvals": 0,
            "required_status_contexts": ["ci/web"]});
        if skipped_ok {
            rule["status_skipped_ok"] = json!(["ci/web"]);
        }
        for (key, value) in more.as_object().unwrap() {
            rule[key] = value.clone();
        }
        self.ok("POST", "/protections", rule);
    }

    fn report(&self, state: &str) {
        let status = json!({"state": state, "context": "ci/web"});
        self.ok("POST", &format!("/statuses/{}", self.head), status);
    }

    /// The state and the words of the required check.
    fn check(&self) -> (String, String) {
        let path = "/alice/demo/merge-requests/1/mergeability";
        let m = api(&self.s, &self.alice, "GET", path, None).json();
        let all = m["requirements"].as_array().unwrap().iter();
        let mut checks = all.filter(|r| r["key"] == "statuses");
        let check = checks.next().unwrap_or_else(|| panic!("{m}"));
        let text = |key: &str| check[key].as_str().unwrap().to_owned();
        (text("state"), text("reason"))
    }
}

#[test]
fn conf_ci_13_skipped_passes_only_where_every_rule_accepts_it() {
    let w = World::start();
    let is = |state: &str, reason: &str| (state.to_owned(), format!("ci/web: {reason}."));
    let refused = is(
        "unmet",
        "skipped, reported by alice, but it has to succeed here",
    );
    let accepted = is("met", "skipped, reported by alice");

    // Nothing reported keeps it waiting, whatever the rule accepts.
    w.rule("main", true, &json!({}));
    assert_eq!(w.check(), is("pending", "no status yet"));
    w.report("skipped");
    assert_eq!(w.check(), accepted);
    w.rule("main", false, &json!({}));
    assert_eq!(w.check(), refused);

    // Another rule for the branch, or a review tier, wants it to run.
    w.rule("main", true, &json!({}));
    w.rule("ma*", false, &json!({}));
    assert_eq!(w.check(), refused);
    w.rule("ma*", true, &json!({}));
    assert_eq!(w.check(), accepted);

    // Neither a verdict nor a failure.
    w.report("neutral");
    let neutral = "neutral, reported by alice, but it has to succeed here";
    assert_eq!(w.check(), is("unmet", neutral));
    w.report("failure");
    assert_eq!(w.check(), is("unmet", "failure, reported by alice"));
}

#[test]
fn conf_ci_13_who_may_report_holds_for_every_state() {
    let w = World::start();
    w.rule(
        "main",
        true,
        &json!({"status_reporters": {"ci/web": ["alice"]}}),
    );
    // The author of the merge request can't say that it needn't run.
    let mut bob = w.s.login("bob", PASSWORD);
    let reporter = create_token(&mut bob, "reports", &["statuses:write"]);
    for state in ["skipped", "neutral", "success"] {
        let status = json!({"state": state, "context": "ci/web"});
        let path = format!("/alice/demo/statuses/{}", w.head);
        let r = api(&w.s, &reporter, "POST", &path, Some(status));
        assert_eq!(r.status, 201, "{}", r.body);
        let (state, reason) = w.check();
        assert!(
            state == "unmet" && reason.contains("the report by bob doesn't count"),
            "{reason}"
        );
    }
    let status = json!({"state": "unknown", "context": "ci/web"});
    let path = format!("/alice/demo/statuses/{}", w.head);
    let r = api(&w.s, &w.alice, "POST", &path, Some(status));
    assert_eq!(r.status, 422, "{}", r.body);
    w.report("skipped");
    assert_eq!(w.check().0, "met");
}

#[test]
fn conf_ci_13_the_form_and_the_api_say_the_same() {
    let w = World::start();
    let mut alice = w.s.login("alice", PASSWORD);
    let settings = "/alice/demo/settings/protections";
    let line = "ci/web or skipped by alice, slath when docs/**";
    let fields = [
        ("pattern", "main"),
        ("push_role", "write"),
        ("required_approvals", "0"),
        ("required_checks", line),
    ];
    let r = submit(&mut alice, settings, settings, &fields);
    assert_eq!(r.status, 303, "{}", r.body);
    let rules = w.ok_get("/protections");
    let rule = &rules.as_array().unwrap()[0];
    assert_eq!(rule["required_status_contexts"], json!(["ci/web"]));
    assert_eq!(rule["status_skipped_ok"], json!(["ci/web"]));
    assert_eq!(
        rule["status_reporters"],
        json!({"ci/web": ["alice", "slath"]})
    );
    let page = alice.get(&format!("{settings}?edit={}", rule["id"].as_str().unwrap()));
    assert!(
        page.body.contains(&format!(">{line}</textarea>")),
        "{}",
        page.body
    );

    let unknown = json!({"pattern": "main", "required_approvals": 0,
        "required_status_contexts": ["ci/web"], "status_skipped_ok": ["ci/wob"]});
    let r = api(
        &w.s,
        &w.alice,
        "POST",
        "/alice/demo/protections",
        Some(unknown),
    );
    assert_eq!(r.status, 422);
    assert!(r.body.contains("status_skipped_ok"), "{}", r.body);

    // Quiet on the pages, too.
    w.report("skipped");
    let commit = alice.get(&format!("/alice/demo/commit/{}", w.head)).body;
    assert!(commit.contains("<li class=\"tone-unknown\">"), "{commit}");
}

/// `web` is only for files of web/. In `stages`, `test` and `late` wait for
/// `build`, and `never` isn't meant for pushes.
const WEB: &str = "\
name: Web
on: {push: {branches: [topic], paths: ['web/**']}}
jobs:
  test: {runs-on: linux, strategy: {matrix: {v: [1, 2]}}, steps: [{run: x}]}
  told: {needs: test, name: '${{ needs.test.result }}', runs-on: linux, steps: [{run: x}]}
";
const STAGES: &str = "\
name: Stages
on: {push: {branches: [topic]}}
jobs:
  build: {runs-on: linux, steps: [{run: x}]}
  test: {needs: build, runs-on: linux, steps: [{run: x}]}
  late: {needs: test, runs-on: linux, steps: [{run: x}]}
  never: {if: github.event_name == 'schedule', runs-on: linux, steps: [{run: x}]}
";

#[test]
fn conf_ci_13_slath_says_what_it_skips() {
    let w = crate::work_orders::World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let files = [
        (".slath/workflows/web.yml", WEB),
        (".slath/workflows/stages.yml", STAGES),
    ];
    commit(&git, &dir, &files);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    settled(&w.s);
    let shown = || {
        settled(&w.s);
        let head = git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
        let path = format!("/commits/{head}/statuses");
        let all = w.api(&w.alice, "GET", &path, None).json();
        let mut shown: Vec<String> = all
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let text = |key: &str| s[key].as_str().unwrap_or("-").to_owned();
                [text("context"), text("state"), text("description")].join(" ")
            })
            .collect();
        shown.sort_unstable();
        shown
    };
    assert!(shown().is_empty(), "neither is meant for main");

    let contexts = ["ci/Web/test 1", "ci/Stages/test", "ci/Stages/never"];
    let rule = json!({"pattern": "main", "required_approvals": 0,
        "required_status_contexts": contexts, "status_skipped_ok": contexts});
    let r = w.api(&w.alice, "POST", "/protections", Some(rule));
    assert_eq!(r.status, 200, "{}", r.body);
    commit(&git, &dir, &[("README", "b")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let mr = json!({"title": "Topic", "source_branch": "topic", "target_branch": "main"});
    let mr = w.api(&w.bob, "POST", "/merge-requests", Some(mr)).json();
    let check = |context: &str| {
        let path = format!("/merge-requests/{}/mergeability", mr["number"]);
        let m = w.api(&w.alice, "GET", &path, None).json();
        let all = m["requirements"].as_array().unwrap().iter();
        let mut reasons = all.filter_map(|r| r["reason"].as_str());
        let start = format!("{context}: ");
        let found = reasons.find_map(|r| r.strip_prefix(&start));
        found.unwrap_or_else(|| panic!("{context}: {m}")).to_owned()
    };
    let nothing = "Nothing that it's for has changed";
    // The name of `told` depends on a job that never ran.
    let web = [1, 2].map(|v| format!("ci/Web/test {v} skipped {nothing}"));
    let never = "ci/Stages/never skipped Its `if` doesn't hold";
    let expected = ["ci/Stages/build pending -", never, &web[0], &web[1]];
    assert_eq!(shown(), expected);
    assert_eq!(check("ci/Web/test 1"), "skipped, reported by Slath.");
    assert_eq!(check("ci/Stages/never"), "skipped, reported by Slath.");
    assert_eq!(check("ci/Stages/test"), "no status yet.");

    // Skipped after a failure is not the same.
    end_jobs(&w.s, 1, "failure", "{}");
    let after = ["late", "test"]
        .map(|job| format!("ci/Stages/{job} skipped A job that it needs hasn't succeeded"));
    let expected = [
        "ci/Stages/build failure -",
        &after[0],
        never,
        &after[1],
        &web[0],
        &web[1],
    ];
    assert_eq!(shown(), expected);
    let reason = "skipped, since a job it needs hasn't succeeded.";
    assert_eq!(check("ci/Stages/test"), reason);

    // Now both have something to do.
    commit(&git, &dir, &[("web/a", "a")]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    let all = shown();
    let web: Vec<&String> = all.iter().filter(|s| s.starts_with("ci/Web")).collect();
    assert_eq!(web, ["ci/Web/test 1 pending -", "ci/Web/test 2 pending -"]);
}

/// Code from outside can't write the filter that spares it a check.
#[test]
fn conf_ci_13_outside_code_does_not_excuse_itself() {
    let w = crate::work_orders::World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    let on = |paths: &str| {
        format!(
            "name: Web\non: {{pull_request: {{paths: ['{paths}']}}}}\njobs: {{test: {{runs-on: linux, steps: [{{run: x}}]}}}}\n"
        )
    };
    let path = ".slath/workflows/web.yml";
    commit(&git, &dir, &[(path, &on("web/**"))]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let r = w.api(&w.alice, "PATCH", "", Some(json!({"visibility": "public"})));
    assert!(r.status < 300, "{}", r.body);
    let dave = crate::work_orders::token(&w.s, "dave", &["repo:write", "mrs:write"]);
    let body = json!({"namespace": "dave"});
    crate::fork_merge_requests::fork(&w.s, &dave, body, "/dave/demo/fork");
    let url = http_url(&w.s, &dave, "dave/demo");
    let statuses = |branch: &str, files: &[(&str, &str)]| {
        git.ok(&dir, &["switch", "-qC", branch, "origin/main"]);
        commit(&git, &dir, files);
        git.ok(&dir, &["push", "-q", &url, branch]);
        let mr = json!({"title": branch, "source_repo": "dave/demo", "source_branch": branch});
        let r = w.api(&dave, "POST", "/merge-requests", Some(mr));
        assert_eq!(r.status, 201, "{}", r.body);
        settled(&w.s);
        w.s.db
            .query_one("SELECT concat_ws(' ', count(*), max(state)) FROM commit_statuses")
    };
    assert_eq!(statuses("evasive", &[(path, &on("docs/**"))]), "0");
    assert_eq!(statuses("honest", &[("README", "b")]), "1 skipped");
}
