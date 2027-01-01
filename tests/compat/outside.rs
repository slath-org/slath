// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Merge requests from people without a role: a member looks at them first,
//! only so many are open at once, or none are taken.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::http::{Resp, submit};
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_mr_runs::push_to_fork;
use crate::ci_runs::{CONFIG, commit, settled};
use crate::work_orders::{World, token};

const CHECK: &str = "\
name: Check
on: pull_request
jobs: {build: {runs-on: linux, steps: [{run: make}]}}
";

/// alice/demo with bob and alice's bot as writers and carol as a reader,
/// and dave, who has no role, with a fork.
struct Outside {
    w: World,
    git: GitClient,
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    dave: String,
    fork: String,
}

impl Outside {
    fn start(settings: Value) -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        let (dave, fork) = push_to_fork(&w, &git, &dir, CHECK);
        let world = Self {
            w,
            git,
            _tmp: tmp,
            dir,
            dave,
            fork,
        };
        world.set(settings);
        world
    }

    fn set(&self, settings: Value) {
        let r = self.w.api(&self.w.alice, "PATCH", "", Some(settings));
        assert!(r.status < 300, "{}", r.body);
    }

    /// Dave's fork gets a branch with a commit of its own.
    fn branch(&self, name: &str) {
        self.git.ok(&self.dir, &["switch", "-qc", name, "main"]);
        commit(&self.git, &self.dir, &[(name, name)]);
        self.git.ok(&self.dir, &["push", "-q", &self.fork, name]);
    }

    /// Dave asks to merge a branch of the fork.
    fn propose(&self, branch: &str, more: Value) -> Resp {
        let mut body =
            json!({"title": branch, "source_repo": "dave/demo", "source_branch": branch});
        let more = more.as_object().unwrap().clone();
        body.as_object_mut().unwrap().extend(more);
        self.w
            .api(&self.dave, "POST", "/merge-requests", Some(body))
    }

    fn proposed(&self, branch: &str) -> Value {
        self.branch(branch);
        let r = self.propose(branch, json!({}));
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()
    }

    fn accept(&self, who: &str, number: i64, trust: bool) -> Resp {
        let path = format!("/merge-requests/{number}/accept");
        self.w
            .api(who, "POST", &path, Some(json!({"trust": trust})))
    }

    fn change(&self, who: &str, number: i64, body: Value) -> Resp {
        let path = format!("/merge-requests/{number}");
        self.w.api(who, "PATCH", &path, Some(body))
    }

    /// The numbers in a list, as somebody sees it.
    fn listed(&self, who: Option<&str>, query: &str) -> Vec<i64> {
        self.numbers(who, &format!("/repos/alice/demo/merge-requests{query}"))
    }

    /// The numbers that somebody finds with a search.
    fn found(&self, who: Option<&str>, word: &str) -> Vec<i64> {
        self.numbers(who, &format!("/search/merge-requests?q={word}"))
    }

    fn numbers(&self, who: Option<&str>, path: &str) -> Vec<i64> {
        let path = format!("/api/v1{path}");
        let r = self.w.s.client().api("GET", &path, who, None);
        assert_eq!(r.status, 200, "{}", r.body);
        let items = r.json()["items"].clone();
        let numbers = items.as_array().unwrap().iter();
        numbers.map(|m| m["number"].as_i64().unwrap()).collect()
    }

    /// Who has heard of merge requests and why, by name.
    fn heard(&self) -> String {
        settled(&self.w.s);
        self.w.s.db.query_one(
            "SELECT coalesce(string_agg(x.name || ' ' || n.reason, ', ' ORDER BY x.name), '')
             FROM notifications n JOIN users u ON u.id = n.user_id
             JOIN namespaces x ON x.id = u.namespace_id
             WHERE n.subject_kind = 'merge_request'",
        )
    }

    fn runs(&self) -> usize {
        settled(&self.w.s);
        let runs = self.w.api(&self.w.alice, "GET", "/runs", None).json();
        runs["items"].as_array().unwrap().len()
    }
}

fn code(r: &Resp) -> (u16, String) {
    let code = r.json()["code"].as_str().unwrap_or_default().to_owned();
    (r.status, code)
}

#[test]
fn conf_review_22_nobody_is_bothered_until_a_member_accepts() {
    let o = Outside::start(json!({"outside_merge_requests": "triage"}));
    let (alice, bob, carol, dave) = (&o.w.alice, &o.w.bob, &o.w.carol, &o.dave);
    // Carol watches the repository, as alice does since she made it.
    let mut page = o.w.s.login("carol", PASSWORD);
    let watching = [("state", "watching")];
    let r = submit(
        &mut page,
        "/alice/demo",
        "/alice/demo/subscription",
        &watching,
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let more = json!({"reviewers": ["bob"], "description": "Fixes #1. @alice, look!"});
    let r = o.propose("topic", more);
    assert_eq!(r.status, 201, "{}", r.body);
    let m = r.json();
    let n = m["number"].as_i64().unwrap();
    assert_eq!(m["attention"], "triage", "{m}");

    // Not the reviewer, not who watches, and not whom it mentions.
    assert_eq!(o.heard(), "");
    assert_eq!(o.runs(), 0);
    let mentioned = "SELECT count(*)::text FROM timeline_events WHERE kind = 'referenced'";
    assert_eq!(o.w.s.db.query_one(mentioned), "0");
    // Members ask for it, its author always sees it, and nobody else does.
    for who in [Some(alice.as_str()), Some(bob), Some(carol), None] {
        assert_eq!(o.listed(who, ""), [0_i64; 0]);
        assert_eq!(o.found(who, "topic"), [0_i64; 0]);
    }
    assert_eq!(o.listed(Some(dave), ""), [n]);
    assert_eq!(o.found(Some(dave), "topic"), [n]);
    assert_eq!(o.listed(Some(bob), "?attention=triage"), [n]);
    assert_eq!(o.listed(Some(carol), "?attention=triage"), [0_i64; 0]);
    assert_eq!(o.listed(None, "?attention=triage"), [0_i64; 0]);
    // Whoever has the link can read it, but nobody can merge it.
    let path = format!("/merge-requests/{n}");
    assert_eq!(o.w.api(carol, "GET", &path, None).status, 200);
    let merge = json!({"expected_head_oid": m["head_oid"]});
    let r =
        o.w.api(alice, "POST", &format!("{path}/merge"), Some(merge));
    assert_eq!(code(&r), (409, "not_mergeable".to_owned()), "{}", r.body);

    // A member's answer reaches its author, and whom the member names.
    let answer = json!({"body": "@alice, is this for you?"});
    let r =
        o.w.api(bob, "POST", &format!("{path}/comments"), Some(answer));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(o.heard(), "alice mentioned, dave author");

    // Neither its author, nor a reader, nor a bot that may write.
    for who in [dave, carol, &o.w.agent] {
        assert_eq!(o.accept(who, n, false).status, 403);
    }
    let r = o.accept(bob, n, false);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["attention"], "ready");
    let after = "alice mentioned, bob review_requested, carol watching, dave author";
    // Bob did it, so nobody has to tell him.
    let after = after.replace("bob review_requested, ", "");
    assert_eq!(o.heard(), after);
    assert_eq!(o.w.s.db.query_one(mentioned), "1");
    assert_eq!(o.listed(None, ""), [n]);
    assert_eq!(o.found(None, "topic"), [n]);
    // CI starts, but accepting isn't approving what it would run.
    assert_eq!(o.runs(), 1);
    let run = o.w.api(alice, "GET", "/runs/1", None).json();
    assert_eq!(run["state"], "awaiting_approval", "{run}");

    // Once more changes nothing.
    let emails = "SELECT count(*)::text FROM jobs WHERE kind = 'notify.fanout'";
    let before = o.w.s.db.query_one(emails);
    assert_eq!(o.accept(alice, n, false).status, 200);
    assert_eq!(o.heard(), after);
    assert_eq!(o.w.s.db.query_one(emails), before);
    // A later push doesn't send it back.
    commit(&o.git, &o.dir, &[("more", "more")]);
    o.git.ok(&o.dir, &["push", "-q", &o.fork, "HEAD:topic"]);
    assert_eq!(o.runs(), 2);
    let m = o.w.api(alice, "GET", &path, None).json();
    assert_eq!(
        (&m["attention"], &m["revisions"]),
        (&json!("ready"), &json!(2))
    );
}

#[test]
fn conf_review_22_the_reviewer_hears_of_it_once_it_is_accepted() {
    let o = Outside::start(json!({"outside_merge_requests": "triage"}));
    let r = o.propose(
        "topic",
        json!({"reviewers": ["bob"], "assignees": ["carol"]}),
    );
    let n = r.json()["number"].as_i64().unwrap();
    assert_eq!(o.heard(), "");
    assert_eq!(o.accept(&o.w.alice, n, false).status, 200);
    let heard = o.heard();
    assert!(heard.contains("bob review_requested"), "{heard}");
    assert!(heard.contains("carol "), "{heard}");
    // One of a member never waits, whoever may see it.
    o.git.ok(&o.dir, &["push", "-q", "origin", "HEAD:of-bob"]);
    let body = json!({"title": "Mine", "source_branch": "of-bob"});
    let r = o.w.api(&o.w.bob, "POST", "/merge-requests", Some(body));
    assert_eq!(r.json()["attention"], "ready", "{}", r.body);
}

#[test]
fn conf_review_22_trusted_contributors_do_not_wait() {
    let o = Outside::start(json!({"outside_merge_requests": "triage"}));
    let attention = |branch: &str| o.proposed(branch)["attention"].clone();
    let first = o.proposed("one");
    assert_eq!(first["attention"], "triage");
    let r = o.accept(&o.w.bob, first["number"].as_i64().unwrap(), true);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(attention("two"), "ready");
    let r = o.w.api(&o.w.bob, "GET", "/trusted-contributors", None);
    let of = |r: Resp| {
        let items = r.json()["items"].clone();
        let of = items.as_array().unwrap().iter();
        of.map(|t| format!("{} by {}", t["username"], t["trusted_by"]).replace('"', ""))
            .collect::<Vec<_>>()
    };
    assert_eq!(of(r), ["dave by bob"]);
    // It's no role, and only who may triage sees the list or changes it.
    let r = o.w.api(&o.dave, "PUT", "/labels/x", Some(json!({})));
    assert!(r.status >= 400, "{}", r.body);
    let one = "/trusted-contributors/dave";
    for who in [&o.dave, &o.w.carol] {
        let r = o.w.api(who, "GET", "/trusted-contributors", None);
        assert_eq!(r.status, 403, "{}", r.body);
        assert_eq!(o.w.api(who, "PUT", one, None).status, 403);
        assert_eq!(o.w.api(who, "DELETE", one, None).status, 403);
    }
    // An agent can sort, but it's people who trust people.
    assert_eq!(o.w.api(&o.w.agent, "PUT", one, None).status, 403);
    assert_eq!(o.w.api(&o.w.alice, "DELETE", one, None).status, 204);
    assert_eq!(attention("three"), "triage");
    let audited = "SELECT string_agg(action, ', ' ORDER BY id) FROM audit_events
                   WHERE action LIKE 'contributor.%'";
    let both = "contributor.trust, contributor.untrust";
    assert_eq!(o.w.s.db.query_one(audited), both);

    // Dave's bot is as Dave is, and it's Dave whom they trust.
    let (ok, out, err) = o.w.s.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "dave",
            "--name",
            "dave-agent",
            "--token-scopes",
            "repo:write,mrs:write",
            "--repo",
            "dave/demo",
            "--repo",
            "alice/demo",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    let writes = json!({"role": "write"});
    let r = o.w.s.client().api(
        "PUT",
        "/api/v1/repos/dave/demo/collaborators/dave-agent",
        Some(&o.dave),
        Some(&writes),
    );
    assert!(r.status < 300, "{}", r.body);
    let agent: Value = serde_json::from_str(&out).unwrap();
    let agent = agent["token"].as_str().unwrap();
    let r =
        o.w.api(&o.w.alice, "PUT", "/trusted-contributors/dave-agent", None);
    assert_eq!(r.status, 422, "{}", r.body);
    let open = |branch: &str| {
        o.branch(branch);
        let body = json!({"title": branch, "source_repo": "dave/demo", "source_branch": branch});
        let r = o.w.api(agent, "POST", "/merge-requests", Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()
    };
    let m = open("four");
    assert_eq!(m["attention"], "triage", "{m}");
    let r = o.accept(&o.w.alice, m["number"].as_i64().unwrap(), true);
    assert_eq!(r.json()["attention"], "iterating", "{}", r.body);
    assert_eq!(open("five")["attention"], "iterating");
    assert_eq!(attention("six"), "ready");
}

#[test]
fn conf_review_22_a_repository_can_limit_or_refuse_them() {
    let o = Outside::start(json!({"outside_open_max": 2}));
    let first = o.proposed("one");
    assert_eq!(first["attention"], "ready", "{first}");
    let first = first["number"].as_i64().unwrap();
    o.proposed("two");
    o.branch("three");
    let r = o.propose("three", json!({}));
    assert_eq!(code(&r), (409, "too_many_open".to_owned()));
    assert!(r.body.contains("have 2 merge requests open"), "{}", r.body);
    assert_eq!(o.listed(None, "?state=all").len(), 2);
    // Closing one makes room, and reopening it needs room, too.
    let state = |state: &str| json!({"state": state});
    assert_eq!(o.change(&o.dave, first, state("closed")).status, 200);
    let r = o.propose("three", json!({}));
    assert_eq!(r.status, 201, "{}", r.body);
    let r = o.change(&o.dave, first, state("open"));
    assert_eq!(code(&r), (409, "too_many_open".to_owned()));
    // The limit isn't for members.
    assert_eq!(o.change(&o.w.bob, first, state("open")).status, 200);

    o.set(json!({"outside_merge_requests": "members", "outside_open_max": null}));
    o.branch("four");
    let r = o.propose("four", json!({}));
    assert_eq!(code(&r), (409, "members_only".to_owned()));
    // The open ones stay as they were, but don't come back.
    assert_eq!(o.listed(None, "").len(), 3);
    assert_eq!(o.change(&o.dave, first, state("closed")).status, 200);
    let r = o.change(&o.dave, first, state("open"));
    assert_eq!(code(&r), (409, "members_only".to_owned()));
    let trust = o.w.api(&o.w.bob, "PUT", "/trusted-contributors/dave", None);
    assert_eq!(trust.status, 204, "{}", trust.body);
    assert_eq!(o.propose("four", json!({})).status, 201);

    // Only who may change settings, and only what makes sense.
    let r = o.w.api(
        &o.w.bob,
        "PATCH",
        "",
        Some(json!({"outside_merge_requests": "open"})),
    );
    assert_eq!(r.status, 403, "{}", r.body);
    for wrong in [
        json!({"outside_merge_requests": "nobody"}),
        json!({"outside_open_max": 0}),
        json!({"outside_open_max": 101}),
    ] {
        let r = o.w.api(&o.w.alice, "PATCH", "", Some(wrong));
        assert_eq!(r.status, 422, "{}", r.body);
    }
}

#[test]
fn conf_review_22_closing_says_why_and_a_member_decides_about_reopening() {
    let o = Outside::start(json!({
        "outside_merge_requests": "triage",
        "ai_disclosure": "outside",
    }));
    let m = o.proposed("one");
    let n = m["number"].as_i64().unwrap();
    // The repository wants to know how much AI did before it decides.
    let r = o.accept(&o.w.bob, n, false);
    assert_eq!(code(&r), (409, "disclosure_missing".to_owned()));
    let because = |why: &str| json!({"state": "closed", "close_reason": why});
    assert_eq!(o.change(&o.dave, n, because("spam")).status, 403);
    assert_eq!(o.change(&o.w.agent, n, because("no")).status, 422);
    // A bot that may write can sort them.
    let r = o.change(&o.w.agent, n, because("policy"));
    assert_eq!(r.status, 200, "{}", r.body);
    let closed = r.json();
    assert_eq!(closed["close_reason"], "policy", "{closed}");
    assert_eq!(o.accept(&o.w.bob, n, false).status, 409);
    assert_eq!(o.listed(None, "?state=closed"), [0_i64; 0]);

    let open = json!({"state": "open"});
    let r = o.change(&o.dave, n, open.clone());
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("Only a member can reopen it"), "{}", r.body);
    let r = o.change(&o.w.bob, n, open);
    let m = r.json();
    assert_eq!(m["attention"], "triage", "{m}");
    assert_eq!(m["close_reason"], Value::Null, "{m}");
    // Without a reason, its author can change their mind.
    assert_eq!(o.change(&o.dave, n, json!({"state": "closed"})).status, 200);
    assert_eq!(o.change(&o.dave, n, json!({"state": "open"})).status, 200);
}

#[test]
fn conf_review_22_reopening_does_not_go_around_triage() {
    let o = Outside::start(json!({"outside_merge_requests": "open"}));
    let n = o.proposed("one")["number"].as_i64().unwrap();
    o.set(json!({"outside_merge_requests": "triage"}));
    let again = |state: &str| {
        let r = o.change(&o.dave, n, json!({"state": state}));
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["attention"].as_str().unwrap().to_owned()
    };
    // It was opened when nobody had to look first.
    assert_eq!(again("closed"), "ready");
    assert_eq!(again("open"), "triage");
    assert_eq!(o.listed(Some(&o.w.bob), "?attention=triage"), [n]);
    // Once a member has accepted it, it stays accepted.
    assert_eq!(o.accept(&o.w.bob, n, false).status, 200);
    assert_eq!(again("closed"), "ready");
    assert_eq!(again("open"), "ready");
}

#[test]
fn conf_review_22_whoever_has_blocked_its_author_hears_nothing_of_it() {
    let o = Outside::start(json!({"outside_merge_requests": "triage"}));
    let carol = token(&o.w.s, "carol", &["user:write"]);
    let mut c = o.w.s.client();
    let r = c.api("PUT", "/api/v1/user/blocks/dave", Some(&carol), None);
    assert!(r.status < 300, "{}", r.body);
    let more = json!({"description": "@carol and @alice, look!"});
    let r = o.propose("topic", more);
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    // Bob lets it out, but the words are dave's.
    assert_eq!(o.accept(&o.w.bob, n, false).status, 200);
    let heard = o.heard();
    assert!(heard.contains("alice mentioned"), "{heard}");
    assert!(!heard.contains("carol"), "{heard}");
}

#[test]
fn conf_review_22_an_organization_trusts_for_all_its_repositories() {
    let o = Outside::start(json!({"outside_merge_requests": "triage"}));
    let owner = token(&o.w.s, "alice", &["user:write", "repo:write", "mrs:write"]);
    let api = |who: &str, method: &str, path: &str, body: Option<Value>| {
        let path = format!("/api/v1{path}");
        o.w.s.client().api(method, &path, Some(who), body.as_ref())
    };
    let r = api(&owner, "POST", "/orgs", Some(json!({"name": "acme"})));
    assert_eq!(r.status, 201, "{}", r.body);
    let r = api(&owner, "GET", "/orgs/acme/trusted-contributors", None);
    assert_eq!((r.status, &r.json()["items"]), (200, &json!([])));
    // A scope of its own kind is needed, and the right to manage it.
    let one = "/orgs/acme/trusted-contributors/dave";
    assert_eq!(api(&o.w.alice, "PUT", one, None).status, 403);
    let bob = token(&o.w.s, "bob", &["user:write"]);
    assert_eq!(api(&bob, "PUT", one, None).status, 404);
    assert_eq!(api(&owner, "PUT", one, None).status, 204);
    let r = api(&owner, "GET", "/orgs/acme/trusted-contributors", None);
    assert_eq!(r.json()["items"][0]["username"], "dave", "{}", r.body);
    // It counts where the organization owns the repository.
    let moved = "UPDATE repositories SET namespace_id = (SELECT id FROM namespaces WHERE name = 'acme')
                 WHERE name = 'demo' AND namespace_id = (SELECT id FROM namespaces WHERE name = 'alice')";
    assert_eq!(o.proposed("one")["attention"], "triage");
    o.w.s.db.execute(moved);
    o.branch("two");
    let body = json!({"title": "two", "source_repo": "dave/demo", "source_branch": "two"});
    let r = api(
        &o.dave,
        "POST",
        "/repos/acme/demo/merge-requests",
        Some(body),
    );
    assert_eq!(r.json()["attention"], "ready", "{}", r.body);
    assert_eq!(api(&owner, "DELETE", one, None).status, 204);
}
