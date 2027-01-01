// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Agents that run as CI jobs: they claim the work orders of a bot with the
//! identity of the job, and nobody stores one of the bot's tokens.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_identities::ask;
use crate::ci_mr_runs::open;
use crate::ci_reports::{end, report};
use crate::ci_runs::{clone, commit, settled};
use crate::ci_slath_runner::{Machine, logs, states};
use crate::ci_tasks::{next, register};
use crate::fork_merge_requests::http_url;
use crate::work_orders::{World, events};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const AGENT: &str = "\
name: Agent
on: {push: {}, pull_request: {}}
permissions: {contents: read, id-token: write}
jobs:
  work: {runs-on: linux, steps: [{run: x}]}
";

const FILE: &str = ".slath/workflows/agent.yml";

/// Alice's `agent` with an order, and a runner.
struct Agent {
    w: World,
    git: GitClient,
    tmp: tempfile::TempDir,
    runner: String,
}

impl Agent {
    fn start() -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        clone(&w, &git, &tmp.path().join("work"));
        let runner = register(&w, &json!({}));
        let r = w.delegate(&w.alice, json!({"bot": "agent"}));
        assert_eq!(r.status, 201, "{}", r.body);
        Self {
            w,
            git,
            tmp,
            runner,
        }
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("work")
    }

    /// Lets the bot trust a workflow, as its page does.
    fn trust(&self, repo: &str, file: &str) {
        self.w.s.db.execute(&format!(
            "INSERT INTO bot_workflows (id, bot_id, repo_id, path)
             SELECT gen_random_uuid(), u.id, p.id, '{file}'
             FROM users u JOIN namespaces n ON n.id = u.namespace_id, repositories p
             WHERE n.name = 'agent' AND p.name = '{repo}'"
        ));
    }

    /// The job of a push of these files to a branch.
    fn job_of(&self, branch: &str, files: &[(&str, &str)]) -> Value {
        commit(&self.git, &self.dir(), files);
        let to = format!("HEAD:{branch}");
        self.git
            .ok(&self.dir(), &["push", "-q", "-f", "origin", &to]);
        settled(&self.w.s);
        next(&self.w.s, &self.runner)
    }

    fn identity(&self, job: &Value, audience: &str) -> String {
        let r = ask(
            &self.w.s,
            &job["identity"],
            &format!("&audience={audience}"),
        );
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["value"].as_str().unwrap().to_owned()
    }

    fn claim(&self, credential: &str) -> Resp {
        self.w.api(credential, "POST", "/work-orders/1/claim", None)
    }

    fn end(&self, job: &Value) {
        report(&self.w.s, &self.runner, job, &end("success"));
    }
}

#[test]
fn conf_ci_19_a_job_claims_and_writes_only_for_its_order() {
    let a = Agent::start();
    let w = &a.w;
    a.trust("demo", FILE);
    let job = a.job_of("main", &[(FILE, AGENT)]);
    let identity = a.identity(&job, "work-orders:agent");

    // It finds the order with it, and reads nothing else.
    let r =
        w.s.client()
            .api("GET", "/api/v1/user/work-orders", Some(&identity), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()[0]["number"], 1);
    for path in ["/issues/1", "/commits", "/work-orders/1/events"] {
        let status = w.api(&identity, "GET", path, None).status;
        assert!([403, 404].contains(&status), "{path}: {status}");
    }
    let r = a.claim(&identity);
    assert_eq!(r.status, 201, "{}", r.body);
    let task = r.json()["token"].as_str().unwrap().to_owned();
    assert!(task.starts_with("slath_tsk_"));

    // It writes with the order's token on the order's branches, and with
    // neither anywhere else.
    let (git, dir) = (&a.git, a.dir());
    commit(git, &dir, &[("fix.txt", "fixed")]);
    let to = |token: &str| http_url(&w.s, token, "alice/demo");
    git.ok(
        &dir,
        &["push", "-q", &to(&task), "HEAD:refs/heads/wo/1/fix"],
    );
    git.fails(&dir, &["push", "-q", &to(&task), "HEAD:refs/heads/main"]);
    for other in [job["token"].as_str().unwrap(), &identity] {
        git.fails(
            &dir,
            &["push", "-q", &to(other), "HEAD:refs/heads/wo/1/more"],
        );
    }
    let all = events(w, 1);
    let claims = all.iter().filter(|event| event.0 == "work_order.claim");
    assert_eq!(claims.count(), 1, "{all:?}");
    let by = "SELECT target FROM work_order_events WHERE action = 'work_order.claim'";
    assert_eq!(w.s.db.query_one(by), "/runs/1");
    // From now on it can't sign in to other services: the agent reads what
    // others have written.
    let r = ask(&w.s, &job["identity"], "&audience=deploy.example.org");
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["errors"][0]["code"], "work_order");
    a.identity(&job, "work-orders:agent");
    // The order pays for the time of the job.
    w.s.db.execute(
        "UPDATE ci_jobs SET started_at = now() - interval '7 minutes' WHERE state = 'running'",
    );
    let order = w.api(&w.alice, "GET", "/work-orders/1", None).json();
    assert!([7, 8].contains(&order["used_ci_minutes"].as_i64().unwrap()));

    // Both end with the job.
    assert_eq!(
        w.api(&task, "GET", "/work-orders/1", None).status,
        200,
        "it still runs"
    );
    a.end(&job);
    assert_eq!(w.api(&task, "GET", "/work-orders/1", None).status, 401);
    assert_eq!(a.claim(&identity).status, 401);
}

#[test]
fn conf_ci_19_only_a_trusted_workflow_of_the_default_branch_claims() {
    let a = Agent::start();
    let w = &a.w;
    let refused = |identity: &str, why: &str| {
        let r = a.claim(identity);
        assert_eq!(r.status, 401, "{why}: {}", r.body);
        assert!(
            r.body.contains("doesn’t act for a bot"),
            "{why}: {}",
            r.body
        );
    };
    let job = a.job_of("main", &[(FILE, AGENT)]);
    let identity = a.identity(&job, "work-orders:agent");
    refused(&identity, "nobody trusts the workflow");
    a.trust("demo", ".slath/workflows/other.yml");
    refused(&identity, "another file");
    a.trust("demo", FILE);
    for audience in ["sigstore", "work-orders:", "work-orders:claimer", "agent"] {
        refused(&a.identity(&job, audience), audience);
    }
    assert_eq!(a.claim(&identity).status, 201);
    // What it says can't be changed.
    let (start, signature) = identity.rsplit_once('.').unwrap();
    let (header, _) = start.split_once('.').unwrap();
    refused(&format!("{header}.e30.{signature}"), "other claims");

    // Without the bot's word it's over at once.
    w.s.db.execute("DELETE FROM bot_workflows");
    refused(&identity, "no longer trusted");
    a.trust("demo", FILE);
    a.end(&job);

    // Whoever may push can change the workflow on a branch of their own.
    let job = a.job_of("topic", &[("a.txt", "a")]);
    refused(&a.identity(&job, "work-orders:agent"), "another branch");
    a.end(&job);
    open(
        w,
        &w.alice,
        json!({"source_branch": "topic", "title": "Topic"}),
    );
    settled(&w.s);
    let job = next(&w.s, &a.runner);
    refused(&a.identity(&job, "work-orders:agent"), "a merge request");
}

#[test]
fn conf_ci_19_a_job_works_on_one_order() {
    let a = Agent::start();
    let w = &a.w;
    a.trust("demo", FILE);
    let r = w.api(
        &w.alice,
        "POST",
        "/issues",
        Some(json!({"title": "Second"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let issue = r.json()["number"].clone();
    let second = json!({"bot": "agent", "target": {"issue": issue}});
    assert_eq!(w.delegate(&w.alice, second).status, 201);

    let job = a.job_of("main", &[(FILE, AGENT)]);
    let identity = a.identity(&job, "work-orders:agent");
    let first = a.claim(&identity).json()["token"].clone();
    // Again is how a token is renewed.
    let renewed = a.claim(&identity).json()["token"].clone();
    let is_valid = |token: &Value| {
        let r = w.api(token.as_str().unwrap(), "GET", "/work-orders/1", None);
        r.status == 200
    };
    assert_eq!((is_valid(&first), is_valid(&renewed)), (false, true));
    let r = w.api(&identity, "POST", "/work-orders/2/claim", None);
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("One job claims only one"), "{}", r.body);

    // A stopped bot trusts nothing anymore, also after it goes on.
    let (is_ok, _, err) = w.s.slath(&["admin", "bot", "stop", "agent"], None);
    assert!(is_ok, "{err}");
    assert_eq!(a.claim(&identity).status, 401);
    assert_eq!(
        w.s.db.query_one("SELECT count(*)::text FROM bot_workflows"),
        "0"
    );
}

/// The example workflow of the sandbox, as it is but for the bot's name.
#[test]
fn conf_ci_19_the_example_agent_works_as_a_job() {
    let a = Agent::start();
    let w = &a.w;
    a.trust("demo", FILE);
    let examples =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../deploy/compose/agent-sandbox/agent");
    let scripts = a.dir().join("agent");
    std::fs::create_dir(&scripts).unwrap();
    for script in ["scripted-agent", "slath-task-token"] {
        std::fs::copy(examples.join(script), scripts.join(script)).unwrap();
    }
    let workflow = std::fs::read_to_string(examples.join("workflow.yml")).unwrap();
    let workflow = workflow.replace("SLATH_BOT: worker", "SLATH_BOT: agent");
    commit(&a.git, &a.dir(), &[(FILE, &workflow)]);
    a.git
        .ok(&a.dir(), &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    let mut machine = Machine::new(w, 1, &[]);
    machine.start();
    let run = json!({"workflow": "agent.yml", "inputs": {"order": "1"}});
    let r = w.api(&w.alice, "POST", "/runs", Some(run));
    assert_eq!(r.status, 201, "{}", r.body);
    machine.until("the job has ended", || {
        ["work success", "work failure"].contains(&states(&w.s).as_str())
    });
    let log = logs(&w.s);
    assert_eq!(states(&w.s), "work success", "{log}");
    let open = "SELECT string_agg(convert_from(source_ref, 'UTF8'), ' ')
                FROM merge_requests WHERE state = 'open'";
    let source = w.s.db.query_one(open);
    assert!(source.contains("wo/1/git"), "{source}");
    assert!(!log.contains("slath_tsk_"), "{log}");
}
