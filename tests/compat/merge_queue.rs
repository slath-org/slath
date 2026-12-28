// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The merge queue: changes land one after the other, each tested as the
//! commit that the branch then points to.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_reports::{end, report};
use crate::ci_runs::settled;
use crate::ci_tasks::{next, register};
use crate::fork_merge_requests::{commit, eventually};
use crate::work_orders::{World, mcp_call};

/// alice/demo, whose `main` needs the check `ci` and has a queue. Bob opens
/// merge requests, and Alice reports checks and merges.
pub(crate) struct Queue {
    pub w: World,
    /// Alice's, for the reports.
    checks: String,
    pub git: GitClient,
    pub dir: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Queue {
    pub(crate) fn start(config: &str, check: &str, files: &[(&str, &str)]) -> Self {
        let w = World::start_with(config);
        let mut alice = w.s.login("alice", slath_tests::server::PASSWORD);
        let checks = slath_tests::http::create_token(&mut alice, "checks", &["statuses:write"]);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        crate::ci_runs::clone(&w, &git, &dir);
        git.ok(&dir, &["switch", "-qC", "main"]);
        let mut all = vec![("README", "x\n")];
        all.extend(files);
        crate::ci_runs::commit(&git, &dir, &all);
        git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
        let rule = json!({"pattern": "main", "required_status_contexts": [check],
            "required_approvals": 0, "merge_queue_minutes": 60});
        let r = w.api(&w.alice, "POST", "/protections", Some(rule));
        assert!(r.status < 300, "{}", r.body);
        Self {
            w,
            checks,
            git,
            dir,
            _tmp: tmp,
        }
    }

    pub(crate) fn head_of(&self, branch: &str) -> String {
        self.git.ok(&self.dir, &["fetch", "-q", "origin", branch]);
        let head = self.git.ok(&self.dir, &["rev-parse", "FETCH_HEAD"]);
        head.trim().to_owned()
    }

    /// The parents of a commit that only the server has.
    pub(crate) fn parents(&self, commit: &str) -> Vec<String> {
        self.git.ok(&self.dir, &["fetch", "-q", "origin", commit]);
        let line = ["rev-list", "--parents", "-n1", commit];
        let line = self.git.ok(&self.dir, &line);
        line.split_whitespace().skip(1).map(str::to_owned).collect()
    }

    pub(crate) fn mr(&self, n: i64) -> Value {
        let path = format!("/merge-requests/{n}");
        self.w.api(&self.w.alice, "GET", &path, None).json()
    }

    /// Bob pushes a branch off `main` that writes `file`, and opens a merge
    /// request.
    fn open(&self, branch: &str, file: &str) -> i64 {
        let (git, dir): (_, &Path) = (&self.git, &self.dir);
        git.ok(dir, &["switch", "-qC", branch, "main"]);
        std::fs::write(dir.join(file), branch).unwrap();
        commit(git, dir, &format!("{branch}.txt"));
        self.propose(branch)
    }

    /// Bob opens a merge request for the branch that's checked out.
    pub(crate) fn propose(&self, branch: &str) -> i64 {
        self.push(&self.w.bob, branch);
        let body = json!({"title": format!("Add {branch}"), "source_branch": branch});
        let r = self
            .w
            .api(&self.w.bob, "POST", "/merge-requests", Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        let n = r.json()["number"].as_i64().unwrap();
        eventually(&self.w.s, "no revision", || self.mr(n)["revisions"] == 1);
        n
    }

    pub(crate) fn push(&self, who: &str, branch: &str) {
        let url = crate::fork_merge_requests::http_url(&self.w.s, who, "alice/demo");
        let to = format!("HEAD:{branch}");
        self.git.ok(&self.dir, &["push", "-q", &url, &to]);
    }

    /// Alice reports the check `ci` on a commit.
    pub(crate) fn check(&self, commit: &str, state: &str) {
        self.report(commit, state);
        settled(&self.w.s);
    }

    /// The same without waiting for what follows from it.
    fn report(&self, commit: &str, state: &str) {
        let body = json!({"context": "ci", "state": state});
        let path = format!("/statuses/{commit}");
        let r = self.w.api(&self.checks, "POST", &path, Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
    }

    /// Lets the head of a merge request pass, and adds it to the queue.
    pub(crate) fn add(&self, n: i64) {
        self.check(self.mr(n)["head_oid"].as_str().unwrap(), "success");
        let r = self.ask(&self.w.alice, "POST", n);
        assert_eq!(r.status, 200, "{}", r.body);
        settled(&self.w.s);
    }

    pub(crate) fn ask(&self, who: &str, method: &str, n: i64) -> Resp {
        let body = json!({"strategy": "merge-commit", "expected_head_oid": self.mr(n)["head_oid"]});
        let path = format!("/merge-requests/{n}/queue");
        self.w.api(who, method, &path, Some(body))
    }

    /// Of all in the queue: number, state, and candidate.
    fn entries(&self) -> Vec<(i64, String, String)> {
        let queue = self.w.api(&self.w.carol, "GET", "/merge-queue", None);
        let queue = queue.json();
        assert_eq!(queue["branch"], "main", "{queue}");
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let of = |entry: &Value| {
            let place = &entry["queue"];
            let number = entry["number"].as_i64().unwrap();
            (number, text(&place["state"]), text(&place["candidate_oid"]))
        };
        queue["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(of)
            .collect()
    }

    pub(crate) fn candidate(&self, n: i64) -> String {
        let of = self.mr(n)["queue"]["candidate_oid"].clone();
        of.as_str().unwrap_or_default().to_owned()
    }

    /// Why a merge request has left the queue: the reasons, oldest first.
    pub(crate) fn left(&self, n: i64) -> String {
        self.w.s.db.query_one(&format!(
            "SELECT coalesce(string_agg(e.data->>'reason', ' ' ORDER BY e.id), '')
             FROM timeline_events e JOIN merge_requests m ON m.id = e.subject_id
             WHERE m.number = {n} AND e.kind = 'dequeued'"
        ))
    }
}

const OFF: &str = "";

#[test]
fn conf_review_18_what_lands_is_what_was_tested() {
    let q = Queue::start(OFF, "ci", &[]);
    let (a, b, c) = (q.open("a", "one"), q.open("b", "two"), q.open("c", "one"));
    let main = q.head_of("main");

    // Nothing gets around the queue, and nobody gets in without the check.
    let body = json!({"expected_head_oid": q.mr(a)["head_oid"]});
    let early = q.ask(&q.w.alice, "POST", a);
    assert_eq!(
        (early.status, &early.json()["code"]),
        (409, &json!("not_mergeable"))
    );
    q.check(q.mr(a)["head_oid"].as_str().unwrap(), "success");
    let path = format!("/merge-requests/{a}/merge");
    let direct = q.w.api(&q.w.alice, "POST", &path, Some(body));
    assert_eq!(
        (direct.status, &direct.json()["code"]),
        (409, &json!("merge_queue"))
    );
    assert_eq!(
        q.ask(&q.w.carol, "POST", a).status,
        403,
        "readers can't merge"
    );

    for n in [a, b, c] {
        q.add(n);
    }
    let entries = q.entries();
    let states: Vec<_> = entries.iter().map(|(n, state, _)| (*n, &**state)).collect();
    assert_eq!(states, [(a, "testing"), (b, "testing"), (c, "blocked")]);
    let (first, second) = (entries[0].2.clone(), entries[1].2.clone());
    // Each builds on the one ahead, so both are tested at the same time.
    let head = |n: i64| q.mr(n)["head_oid"].as_str().unwrap().to_owned();
    assert_eq!(q.parents(&first), [main, head(a)]);
    assert_eq!(q.parents(&second), [first.clone(), head(b)]);
    let queued = q.mr(b)["queue"].clone();
    assert_eq!(
        (&queued["position"], &queued["length"]),
        (&json!(2), &json!(3))
    );
    crate::fork_merge_requests::the_list_agrees(&q.w.s, &q.w.alice);
    let why = q.mr(c)["queue"]["waits_for"].to_string();
    assert_eq!(why, "\"It conflicts with a change ahead in: one.\"");
    let refs = q.git.ok(
        &q.dir,
        &["ls-remote", "origin", "refs/merge-requests/*/queued"],
    );
    assert!(refs.contains(&first) && refs.contains(&second), "{refs}");
    let asked = json!({"ns": "alice", "repo": "demo", "number": b});
    let by_agent = mcp_call(&q.w, &q.w.agent, "get_merge_request", asked);
    assert!(by_agent.to_string().contains(&second), "{by_agent}");

    // A failure may come from what's ahead, so it only counts for the first.
    q.check(&second, "failure");
    assert_eq!(q.entries().len(), 3);
    q.check(&first, "success");
    assert_eq!(q.mr(a)["state"], "merged");
    assert_eq!(q.head_of("main"), first, "bit for bit");
    assert_eq!(q.left(b), "checks");
    // What was ahead is on the branch now, and the conflict with it is real.
    assert_eq!(q.left(c), "conflicts");
    assert!(q.entries().is_empty());
    let refs = ["ls-remote", "origin", "refs/merge-requests/*/queued"];
    assert_eq!(q.git.ok(&q.dir, &refs), "", "nothing stays behind");
    let kept = "SELECT string_agg(outcome, ' ' ORDER BY id) FROM merge_queue_candidates";
    assert_eq!(q.w.s.db.query_one(kept), "landed failed");
}

#[test]
fn conf_review_18_what_is_landing_is_not_built_again() {
    let q = Queue::start(OFF, "ci", &[]);
    let (a, b) = (q.open("a", "one"), q.open("b", "two"));
    q.add(a);
    q.add(b);
    let (first, second) = (q.candidate(a), q.candidate(b));
    // The branch moves long before the database says that it has landed.
    q.w.s.db.execute(
        "CREATE FUNCTION slowly() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN PERFORM pg_sleep(2); RETURN NULL; END $$",
    );
    q.w.s.db.execute(
        "CREATE TRIGGER slowly AFTER UPDATE OF state ON merge_requests FOR EACH ROW
         WHEN (NEW.state = 'merged') EXECUTE FUNCTION slowly()",
    );
    q.report(&first, "success");
    eventually(&q.w.s, "main didn't move", || q.head_of("main") == first);
    assert_eq!(q.mr(a)["state"], "open", "it's still landing");
    // Meanwhile, the queue is told to go on.
    q.check(&second, "pending");
    assert_eq!(q.mr(a)["state"], "merged");
    let built = "SELECT string_agg(coalesce(outcome, 'open'), ' ' ORDER BY id)
                 FROM merge_queue_candidates";
    assert_eq!(q.w.s.db.query_one(built), "landed open");
    assert_eq!(q.candidate(b), second);
}

#[test]
fn conf_review_18_a_conflict_with_what_has_landed_ends_the_wait() {
    let q = Queue::start(OFF, "ci", &[]);
    let (a, b) = (q.open("a", "one"), q.open("b", "one"));
    q.add(a);
    q.add(b);
    let blocked = q.mr(b)["queue"].clone();
    assert_eq!(blocked["state"], "blocked", "{blocked}");
    // The commit that it couldn't be built on is the branch now.
    q.check(&q.candidate(a), "success");
    assert_eq!(q.mr(a)["state"], "merged");
    assert_eq!(q.left(b), "conflicts");
    assert!(q.entries().is_empty());
}

#[test]
fn conf_review_18_the_queue_goes_on_after_whatever_happens() {
    let q = Queue::start(OFF, "ci", &[]);
    let all = [
        q.open("a", "1"),
        q.open("b", "2"),
        q.open("c", "3"),
        q.open("d", "4"),
    ];
    for n in all {
        q.add(n);
    }
    let [a, b, c, d] = all;
    let waits = |all: &[i64]| {
        let entries = q.entries();
        let waits: Vec<i64> = entries.iter().map(|entry| entry.0).collect();
        assert_eq!(waits, all);
    };

    // The first fails: those behind it are built again without it.
    let old = q.candidate(b);
    q.check(&q.candidate(a), "failure");
    waits(&[b, c, d]);
    assert_ne!(q.candidate(b), old);
    assert_eq!(q.parents(&q.candidate(b))[0], q.head_of("main"));
    q.check(&old, "success");
    waits(&[b, c, d]);

    // Someone pushes to the branch: everything is built on that.
    let old = q.candidate(b);
    q.git.ok(&q.dir, &["switch", "-qC", "main", "origin/main"]);
    commit(&q.git, &q.dir, "direct");
    q.push(&q.w.alice, "main");
    settled(&q.w.s);
    assert_ne!(q.candidate(b), old);
    assert_eq!(q.parents(&q.candidate(b))[0], q.head_of("main"));

    // Its author pushes to an entry that Alice has added: she hasn't seen it.
    q.git.ok(&q.dir, &["switch", "-q", "c"]);
    commit(&q.git, &q.dir, "c2.txt");
    q.push(&q.w.bob, "c");
    eventually(&q.w.s, "no second revision", || q.mr(c)["revisions"] == 2);
    settled(&q.w.s);
    waits(&[b, d]);
    assert_eq!(q.left(c), "push");
    assert_eq!(q.parents(&q.candidate(d))[0], q.candidate(b));

    // Taking one out: whoever may merge, and nobody else.
    assert_eq!(q.ask(&q.w.carol, "DELETE", b).status, 403);
    assert_eq!(q.ask(&q.w.alice, "DELETE", b).status, 204);
    settled(&q.w.s);
    waits(&[d]);

    // Added again to land in another way, it's built in that way.
    assert_eq!(q.ask(&q.w.alice, "DELETE", d).status, 204);
    let body = json!({"strategy": "squash", "expected_head_oid": q.mr(d)["head_oid"]});
    let path = format!("/merge-requests/{d}/queue");
    let r = q.w.api(&q.w.alice, "POST", &path, Some(body));
    assert_eq!(r.status, 200, "{}", r.body);
    settled(&q.w.s);
    assert_eq!(q.parents(&q.candidate(d)), [q.head_of("main")]);
    let landing = q.candidate(d);
    q.check(&landing, "success");
    assert_eq!(q.head_of("main"), landing);

    // Merge when ready goes through the queue, too.
    let head = q.mr(b)["head_oid"].clone();
    let body = json!({"strategy": "merge-commit", "expected_head_oid": head});
    let path = format!("/merge-requests/{b}/auto-merge");
    let r = q.w.api(&q.w.alice, "PUT", &path, Some(body));
    assert_eq!(r.status, 200, "{}", r.body);
    settled(&q.w.s);
    waits(&[b]);
    assert_eq!(q.mr(b)["auto_merge"], json!(null));
    // Without a queue, nobody waits in it.
    let rules = q.w.api(&q.w.alice, "GET", "/protections", None).json();
    let rule = format!("/protections/{}", rules[0]["id"].as_str().unwrap());
    assert!(q.w.api(&q.w.alice, "DELETE", &rule, None).status < 300);
    settled(&q.w.s);
    waits(&[]);
    assert_eq!(q.left(b), "manual no_queue");
}

const CI: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const WORKFLOW: &str = "\
name: Checks
on: [pull_request, merge_group]
jobs: {test: {runs-on: linux, steps: [{run: make}]}}
";

#[test]
fn conf_review_18_slaths_ci_tests_the_queue() {
    let q = Queue::start(
        CI,
        "ci/Checks/test",
        &[(".slath/workflows/checks.yml", WORKFLOW)],
    );
    let runner = register(&q.w, &json!({"labels": ["linux"]}));
    let (a, b) = (q.open("a", "1"), q.open("b", "2"));
    for _ in [a, b] {
        report(&q.w.s, &runner, &next(&q.w.s, &runner), &end("success"));
    }
    settled(&q.w.s);
    for n in [a, b] {
        let r = q.ask(&q.w.alice, "POST", n);
        assert_eq!(r.status, 200, "{}", r.body);
    }
    settled(&q.w.s);
    let runs = || {
        q.w.s.db.query_one(
            "SELECT string_agg(concat_ws(' ', commit_oid, convert_from(ref, 'UTF8'), trust, state), E'\\n' ORDER BY number)
             FROM workflow_runs WHERE event = 'merge_group'",
        )
    };
    let candidates = [q.candidate(a), q.candidate(b)];
    let expected = |states: [&str; 2]| {
        let line = |at: usize| {
            let (commit, n) = (&candidates[at], [a, b][at]);
            let state = states[at];
            format!("{commit} refs/merge-requests/{n}/queued trusted {state}")
        };
        format!("{}\n{}", line(0), line(1))
    };
    assert_eq!(runs(), expected(["running", "running"]));
    let mut alice = q.w.s.login("alice", slath_tests::server::PASSWORD);
    let page = alice.get("/alice/demo/runs").body;
    assert_eq!(page.matches("· Merge queue by ").count(), 2, "{page}");

    // The first fails: the second is no longer of interest as it is.
    let first = next(&q.w.s, &runner);
    report(&q.w.s, &runner, &first, &end("failure"));
    settled(&q.w.s);
    assert_eq!(q.left(a), "checks");
    let ended = runs();
    let ended: Vec<&str> = ended.lines().collect();
    assert_eq!(ended.len(), 3, "{ended:?}");
    assert!(ended[1].ends_with(" cancelled"), "{ended:?}");
    let landing = q.candidate(b);
    assert!(ended[2].starts_with(&landing), "{ended:?}");
    report(&q.w.s, &runner, &next(&q.w.s, &runner), &end("success"));
    settled(&q.w.s);
    assert_eq!(q.head_of("main"), landing);
}

#[test]
fn conf_ci_15_a_queued_commit_counts_with_what_is_ahead_of_it() {
    use crate::ci_affected::{FILES, told};
    let config = "[ci]\nenabled = true\n";
    let q = Queue::start(config, "ci", &FILES);
    let (web, api) = (q.open("web", "apps/web/c"), q.open("api", "services/api/c"));
    q.add(web);
    let projects = |told: &Value| told["projects"].clone();
    assert_eq!(projects(&told(&q.w.s)), json!(["web"]));
    // If all of it lands, `main` differs by both.
    q.add(api);
    assert_eq!(projects(&told(&q.w.s)), json!(["api", "web"]));
    let event = q.w.s.db.query_one(
        "SELECT string_agg(event, ' ' ORDER BY number DESC) FROM
             (SELECT * FROM workflow_runs ORDER BY number DESC LIMIT 1) r",
    );
    assert_eq!(event, "merge_group");
}
