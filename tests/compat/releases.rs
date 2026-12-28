// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Releases: a tag with notes and files. Bots and people prepare them,
//! people publish them, and what's published stays as it is.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::{DEMO, GitClient};

use crate::ci_artifacts::hash;
use crate::ci_runs::{clone, commit, settled};
use crate::ci_tasks::{next, register};
use crate::work_orders::{World, url_with};

pub(crate) const CONFIG: &str = "[ci]\nenabled = true\n\
    [limits]\nci_task_wait = \"1s\"\nrelease_asset_bytes = \"1KiB\"\nrelease_assets = 3\n";

pub(crate) struct Releases {
    pub w: World,
    pub git: GitClient,
    pub dir: PathBuf,
    _tmp: tempfile::TempDir,
}

pub(crate) fn sha256(content: &str) -> String {
    hash(content.as_bytes())
}

impl Releases {
    /// `v1` is a tag with a message, `v2` one without.
    pub fn start() -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        clone(&w, &git, &dir);
        commit(&git, &dir, &[("notes.txt", "one")]);
        git.ok(&dir, &["tag", "-am", "The first", "v1"]);
        git.ok(&dir, &["tag", "v2"]);
        git.ok(&dir, &["push", "-q", "--tags", "origin", "HEAD:main"]);
        settled(&w.s);
        let _tmp = tmp;
        Self { w, git, dir, _tmp }
    }

    pub fn create(&self, who: &str, body: &Value) -> Resp {
        self.w.api(who, "POST", "/releases", Some(body.clone()))
    }

    /// The address of a new draft.
    pub fn draft(&self, who: &str, tag: &str) -> String {
        let r = self.create(who, &json!({"tag": tag, "notes": "It **works**."}));
        assert_eq!(r.status, 201, "{}", r.body);
        format!("/releases/{}", r.json()["id"].as_str().unwrap())
    }

    pub fn add(&self, who: &str, draft: &str, name: &str, content: &str) -> Resp {
        let path = format!("/api/v1/repos/alice/demo{draft}/assets/{name}");
        let auth = format!("Bearer {who}");
        let body = ("application/octet-stream", content.as_bytes().to_vec());
        self.w
            .s
            .client()
            .request("PUT", &path, &[("authorization", &auth)], Some(body))
    }

    pub fn publish(&self, who: &str, draft: &str, files: &[(&str, &str)]) -> Resp {
        let files: Vec<Value> = files
            .iter()
            .map(|(name, content)| json!({"name": name, "sha256": sha256(content)}))
            .collect();
        let body = json!({ "expected_assets": files });
        self.w
            .api(who, "POST", &format!("{draft}/publish"), Some(body))
    }

    pub fn withdraw(&self, who: &str, release: &str, reason: &str) -> Resp {
        let body = json!({ "reason": reason });
        self.w
            .api(who, "POST", &format!("{release}/withdraw"), Some(body))
    }

    fn status(&self, who: &str, path: &str) -> u16 {
        self.w.api(who, "GET", path, None).status
    }

    fn tags_of(&self, who: &str, path: &str) -> Vec<String> {
        let list = self.w.api(who, "GET", path, None).json();
        let items = list["items"].as_array().unwrap().iter();
        items
            .map(|release| release["tag"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn code(r: &Resp) -> (u16, String) {
    let body = r.json();
    let of_field = body["errors"][0]["code"].as_str();
    let code = of_field.or(body["code"].as_str()).unwrap_or_default();
    (r.status, code.to_owned())
}

fn says(status: u16, code: &str) -> (u16, String) {
    (status, code.to_owned())
}

#[test]
fn conf_release_01_bots_prepare_and_people_publish() {
    let r = Releases::start();
    let (alice, bob, carol, agent) = (&r.w.alice, &r.w.bob, &r.w.carol, &r.w.agent);

    // Those who only read see no drafts, and strangers nothing at all.
    let v1 = r.draft(agent, "v1");
    let made = r.w.api(bob, "GET", &v1, None).json();
    let head = r.git.ok(&r.dir, &["rev-parse", "HEAD"]);
    assert_eq!(made["commit"], head.trim());
    assert_eq!(
        (&made["title"], &made["state"], &made["author"]),
        (&json!("v1"), &json!("draft"), &json!("agent"))
    );
    assert_eq!(
        (&made["untrusted_content"], &made["origin"]),
        (&json!(true), &json!("bot"))
    );
    assert_eq!(r.status(carol, &v1), 404);
    assert_eq!(r.status(carol, "/releases/tags/v1"), 404);
    assert_eq!(r.status(carol, "/releases?state=draft"), 403);
    let nobody: [String; 0] = [];
    assert_eq!(r.tags_of(carol, "/releases"), nobody);
    assert_eq!(r.tags_of(bob, "/releases?state=draft"), ["v1"]);
    let dave = crate::work_orders::token(&r.w.s, "dave", &["repo:write"]);
    assert_eq!(r.status(&dave, "/releases"), 404);
    assert_eq!(r.create(&dave, &json!({"tag": "v2"})).status, 404);
    assert_eq!(r.create(carol, &json!({"tag": "v2"})).status, 403);

    assert_eq!(r.add(agent, &v1, "tool.tar", "a tool").status, 201);
    assert_eq!(r.add(carol, &v1, "other.tar", "a tool").status, 403);
    assert_eq!(r.publish(agent, &v1, &[("tool.tar", "a tool")]).status, 403);
    assert_eq!(r.publish(carol, &v1, &[("tool.tar", "a tool")]).status, 403);

    // Somebody has added a file that the person hasn't seen.
    assert_eq!(r.add(agent, &v1, "more.tar", "more").status, 201);
    let was = r.publish(bob, &v1, &[("tool.tar", "a tool")]);
    assert_eq!(code(&was), says(409, "assets_differ"));
    let files = [("more.tar", "more"), ("tool.tar", "a tool")];
    let was = r.publish(bob, &v1, &files);
    assert_eq!(was.status, 200, "{}", was.body);

    let seen = r.w.api(carol, "GET", "/releases/latest", None).json();
    assert_eq!(
        (&seen["tag"], &seen["state"], &seen["published_by"]),
        (&json!("v1"), &json!("published"), &json!("bob"))
    );
    let more = json!({"name": "more.tar", "size": 4, "sha256": sha256("more")});
    assert_eq!(seen["assets"][0], more);
    assert_eq!(r.tags_of(carol, "/releases"), ["v1"]);

    // A prerelease isn't the latest one.
    let body = json!({"tag": "v2", "title": "Next", "prerelease": true, "publish": true});
    assert_eq!(r.create(agent, &body).status, 403);
    let was = r.create(alice, &body);
    assert_eq!(
        (was.status, &was.json()["state"]),
        (201, &json!("published"))
    );
    assert_eq!(r.tags_of(carol, "/releases"), ["v2", "v1"]);
    assert_eq!(r.tags_of(carol, "/releases?limit=1"), ["v2"]);
    let latest = r.w.api(carol, "GET", "/releases/latest", None).json();
    assert_eq!(latest["tag"], "v1");
}

#[test]
fn conf_release_01_a_published_release_stays_as_it_is() {
    let r = Releases::start();
    let (alice, bob, agent) = (&r.w.alice, &r.w.bob, &r.w.agent);
    let v1 = r.draft(bob, "v1");
    assert_eq!(r.add(bob, &v1, "tool.tar", "a tool").status, 201);
    assert_eq!(r.publish(bob, &v1, &[("tool.tar", "a tool")]).status, 200);

    let change = |who: &str, body: Value| r.w.api(who, "PATCH", &v1, Some(body));
    assert_eq!(r.add(alice, &v1, "more.tar", "more").status, 409);
    assert_eq!(r.add(alice, &v1, "tool.tar", "another").status, 409);
    let file = format!("{v1}/assets/tool.tar");
    assert_eq!(r.w.api(alice, "DELETE", &file, None).status, 409);
    assert_eq!(r.w.api(alice, "DELETE", &v1, None).status, 409);
    assert_eq!(r.publish(alice, &v1, &[("tool.tar", "a tool")]).status, 409);
    let was = r.create(alice, &json!({"tag": "v1"}));
    assert_eq!(code(&was), says(422, "taken"));
    let was = change(alice, json!({"prerelease": true}));
    assert_eq!(code(&was), says(422, "published"));

    // Its notes can be corrected, and it says so.
    assert_eq!(change(agent, json!({"notes": "Fine"})).status, 403);
    assert_eq!(
        change(bob, json!({"title": "v1"})).json()["corrected_at"],
        Value::Null
    );
    let was = change(alice, json!({"notes": "It mostly works."})).json();
    assert_eq!(was["notes"], "It mostly works.");
    assert!(was["corrected_at"].is_string(), "{was}");

    // Its commit stays, with the tag that somebody has signed or written.
    let object = r.git.ok(&r.dir, &["rev-parse", "v1"]);
    let url = url_with(&r.w, alice);
    r.git.ok(
        &r.dir,
        &["push", "-q", &url, ":refs/tags/v1", ":refs/tags/v2"],
    );
    let now = r.w.api(bob, "GET", "/releases/tags/v1", None).json();
    assert_eq!(now["commit"], was["commit"]);
    let id = v1.rsplit('/').next().unwrap();
    let repo = r.w.s.repo_path(&DEMO);
    let refs = r.git.ok(&repo, &["for-each-ref", "refs/slath/releases"]);
    let pin = format!("{} tag\trefs/slath/releases/{id}", object.trim());
    assert_eq!(refs.trim(), pin);
}

#[test]
fn conf_release_01_a_tag_that_moves_stops_publishing() {
    let r = Releases::start();
    let (alice, bob) = (&r.w.alice, &r.w.bob);
    for tag in ["v3", "main", "", "../v1", "v1^{commit}"] {
        let was = r.create(bob, &json!({ "tag": tag }));
        assert_eq!(code(&was), says(422, "not_found"), "{tag}");
    }
    let v2 = r.draft(bob, "v2");
    commit(&r.git, &r.dir, &[("notes.txt", "two")]);
    r.git.ok(&r.dir, &["tag", "-f", "v2"]);
    let url = url_with(&r.w, alice);
    r.git.ok(&r.dir, &["push", "-qf", &url, "v2"]);
    assert_eq!(code(&r.publish(bob, &v2, &[])), says(409, "tag_moved"));
    r.git.ok(&r.dir, &["push", "-q", &url, ":v2"]);
    assert_eq!(code(&r.publish(bob, &v2, &[])), says(409, "tag_moved"));

    assert_eq!(r.w.api(bob, "DELETE", &v2, None).status, 204);
    r.git.ok(&r.dir, &["push", "-q", &url, "v2"]);
    let v2 = r.draft(bob, "v2");
    assert_eq!(r.publish(bob, &v2, &[]).status, 200);
}

#[test]
fn conf_release_01_files_are_checked() {
    let r = Releases::start();
    let bob = &r.w.bob;
    let v1 = r.draft(bob, "v1");
    let add = |name: &str, content: &str| r.add(bob, &v1, name, content);
    for (name, content, why) in [
        ("a%2Fb", "x", "invalid"),
        (".env", "x", "invalid"),
        ("%20a", "x", "invalid"),
        ("a", "", "empty"),
        ("a?sha256=0", "x", "invalid"),
        (&format!("a?sha256={}", sha256("y")), "x", "mismatch"),
        ("a", &"x".repeat(1025), "too_large"),
    ] {
        assert_eq!(code(&add(name, content)), says(422, why), "{name}");
    }
    let named = format!("Tool.tar?sha256={}", sha256("a tool"));
    assert_eq!(add(&named, "a tool").status, 201);
    // Whoever hasn't heard the answer tries again.
    assert_eq!(add(&named, "a tool").status, 201);
    assert_eq!(code(&add(&named, "another")), says(422, "mismatch"));
    assert_eq!(code(&add("Tool.tar", "another")), says(422, "taken"));
    assert_eq!(code(&add("tool.TAR", "a tool")), says(422, "taken"));
    assert_eq!(add("2", "a tool").status, 201);
    assert_eq!(add("3", "x").status, 201);
    assert_eq!(code(&add("4", "x")), says(422, "too_many"));

    // What's removed from a draft makes room.
    let remove = |name: &str| {
        let path = format!("{v1}/assets/{name}");
        r.w.api(bob, "DELETE", &path, None).status
    };
    assert_eq!(
        (remove("tool.tar"), remove("Tool.tar"), remove("Tool.tar")),
        (404, 204, 404)
    );
    assert_eq!(add("Tool.tar", "another").status, 201);
    let uses = |content: &str| {
        let sha = sha256(content);
        r.w.s.db.query_one(&format!(
            "SELECT concat(max(refcount)) FROM blobs WHERE sha256 = '{sha}'"
        ))
    };
    assert_eq!(
        (uses("a tool"), uses("another"), uses("x")),
        ("1".into(), "1".into(), "1".into())
    );
    let recount = "WITH again AS (SELECT slath_blob_recount()) SELECT count(*)::text FROM again";
    assert_eq!(r.w.s.db.query_one(recount), "1");
    assert_eq!((uses("a tool"), uses("another")), ("1".into(), "1".into()));
}

#[test]
fn conf_release_01_a_withdrawn_release_loses_its_files_and_keeps_its_tag() {
    let r = Releases::start();
    let (alice, bob, carol) = (&r.w.alice, &r.w.bob, &r.w.carol);
    let v1 = r.draft(bob, "v1");
    assert_eq!(r.withdraw(alice, &v1, "Wrong").status, 409);
    assert_eq!(r.add(bob, &v1, "tool.tar", "a tool").status, 201);
    assert_eq!(r.publish(bob, &v1, &[("tool.tar", "a tool")]).status, 200);
    assert_eq!(r.withdraw(bob, &v1, "Wrong").status, 403);
    assert_eq!(code(&r.withdraw(alice, &v1, " ")), says(422, "required"));
    let was = r.withdraw(alice, &v1, "It deletes too much.");
    assert_eq!(was.status, 200, "{}", was.body);

    let seen = r.w.api(carol, "GET", &v1, None).json();
    assert_eq!(
        (
            &seen["state"],
            &seen["withdrawn_by"],
            &seen["withdrawn_reason"]
        ),
        (
            &json!("withdrawn"),
            &json!("alice"),
            &json!("It deletes too much.")
        )
    );
    assert_eq!(seen["assets"][0]["sha256"], sha256("a tool"));
    assert_eq!(r.w.s.db.query_one("SELECT count(*)::text FROM blobs"), "0");
    assert_eq!(r.status(carol, "/releases/latest"), 404);
    assert_eq!(r.tags_of(carol, "/releases"), ["v1"]);

    assert_eq!(
        code(&r.create(alice, &json!({"tag": "v1"}))),
        says(422, "taken")
    );
    assert_eq!(r.withdraw(alice, &v1, "Again").status, 409);
    let change = json!({"notes": "Fine"});
    assert_eq!(r.w.api(alice, "PATCH", &v1, Some(change)).status, 409);
    let events = r.w.s.db.query_one(
        "SELECT string_agg(action, ' ' ORDER BY id) FROM audit_events WHERE target_kind = 'release'",
    );
    assert_eq!(events, "release.published release.withdrawn");
}

const JOB: &str = "\
on: push
jobs:
  release: {runs-on: linux, permissions: {contents: write}, steps: [{run: make release}]}
  test: {runs-on: linux, steps: [{run: make test}]}
";

#[test]
fn conf_release_01_jobs_release_only_the_code_of_people() {
    let r = Releases::start();
    let runner = register(&r.w, &json!({"name": "one"}));
    let push = |file: (&str, &str), who: &str, to: &str| {
        commit(&r.git, &r.dir, &[file]);
        let url = url_with(&r.w, who);
        r.git
            .ok(&r.dir, &["push", "-q", &url, &format!("HEAD:{to}")]);
        settled(&r.w.s);
    };
    let job = |name: &str| {
        let mut tasks = [next(&r.w.s, &runner), next(&r.w.s, &runner)];
        tasks.sort_by_key(|task| task["job"]["id"] != name);
        tasks[0]["token"].as_str().unwrap().to_owned()
    };
    push((".slath/workflows/ci.yml", JOB), &r.w.alice, "main");
    let (release, trust) = (job("release"), |trust: &str| {
        let set = format!("UPDATE ci_jobs SET trust = '{trust}'");
        r.w.s.db.execute(&set);
    });
    let v1 = r.draft(&release, "v1");
    assert_eq!(r.add(&release, &v1, "tool.tar", "a tool").status, 201);
    let files = [("tool.tar", "a tool")];
    // Code from outside only reads, whatever its workflow says.
    trust("external");
    assert_eq!(r.publish(&release, &v1, &files).status, 403);
    assert_eq!(r.status(&release, &v1), 404);
    trust("trusted");
    // Nor does one that a bot has had a part in, even if bots are trusted.
    let by = |who: &str| {
        r.w.s.db.execute(&format!(
            "UPDATE workflow_runs SET vouched_by = ARRAY(SELECT u.id FROM users u
             JOIN namespaces n ON n.id = u.namespace_id WHERE n.name IN ({who}))"
        ));
    };
    by("'alice', 'agent'");
    assert_eq!(r.publish(&release, &v1, &files).status, 404);
    assert_eq!(r.add(&release, &v1, "more.tar", "more").status, 403);
    assert_eq!(r.create(&release, &json!({"tag": "v2"})).status, 403);
    assert_eq!(r.status(&release, &v1), 404);
    by("'alice'");
    let was = r.publish(&release, &v1, &files);
    assert_eq!(was.status, 200, "{}", was.body);
    let seen = was.json();
    assert_eq!(
        (
            &seen["published_by"],
            &seen["published_run"],
            &seen["author"]
        ),
        (&Value::Null, &json!(1), &Value::Null)
    );
    assert_eq!(r.withdraw(&release, &v1, "Wrong").status, 403);

    // It has to ask for that.
    push(("notes.txt", "two"), &r.w.alice, "main");
    let test = job("test");
    assert_eq!(r.create(&test, &json!({"tag": "v2"})).status, 403);
    assert_eq!(r.status(&test, "/releases/latest"), 200);
}
