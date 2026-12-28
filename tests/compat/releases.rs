// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Releases: a tag with notes and files. Bots and people prepare them.

use serde_json::{Value, json};
use slath_tests::http::Resp;
use slath_tests::server::GitClient;

use crate::ci_artifacts::hash;
use crate::ci_runs::{clone, commit, settled};
use crate::work_orders::World;

pub(crate) const CONFIG: &str = "[ci]\nenabled = true\n\
    [limits]\nci_task_wait = \"1s\"\nrelease_asset_bytes = \"1KiB\"\nrelease_assets = 3\n";

pub(crate) struct Releases {
    pub w: World,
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
        Self { w, _tmp }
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
