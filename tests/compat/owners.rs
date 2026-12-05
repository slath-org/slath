// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Owners per area (REVIEW-24): `OWNERS.toml` files on the default branch
//! name who owns each area, and protection can require an approval from
//! the owners of every area a merge request touches.

use serde_json::{Value, json};
use slath_tests::http::{Client, create_repo, create_token, submit};
use slath_tests::server::{PASSWORD, TestServer};

pub(crate) struct Org {
    pub s: TestServer,
    pub alice: String,
}

impl Org {
    pub fn api(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> slath_tests::http::Resp {
        self.s.client().api(
            method,
            &format!("/api/v1/repos/acme/app{path}"),
            Some(token),
            body.as_ref(),
        )
    }
}

fn post(c: &mut Client, page: &str, action: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, action, fields);
    assert_eq!(r.status, 303, "{action}: {}", r.body);
}

/// The organization acme with the private repository acme/app: bob,
/// carol, and dave write; the team acme/dba has carol, acme/leads has
/// dave.
pub(crate) fn org() -> Org {
    let s = TestServer::start();
    for u in ["bob", "carol", "dave"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    post(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(create_repo(&mut a, "acme", "app", "private").status, 303);
    for who in ["bob", "carol", "dave"] {
        post(
            &mut a,
            "/acme/-/members",
            "/acme/-/members",
            &[("username", who), ("role", "member")],
        );
    }
    for (team, member) in [("dba", "carol"), ("leads", "dave")] {
        post(
            &mut a,
            "/acme/-/teams",
            "/acme/-/teams",
            &[("name", team), ("description", "")],
        );
        post(
            &mut a,
            &format!("/acme/-/teams/{team}"),
            &format!("/acme/-/teams/{team}/members"),
            &[("username", member)],
        );
    }
    let alice = create_token(&mut a, "alice", &["repo:write", "mrs:write"]);
    let o = Org { s, alice };
    for who in ["bob", "carol", "dave"] {
        let r = o.api(
            &o.alice,
            "PUT",
            &format!("/collaborators/{who}"),
            Some(json!({"role": "write"})),
        );
        assert!(r.status < 300, "{}", r.body);
    }
    o
}

#[test]
fn conf_review_24_protection_requires_owners_with_an_override_team() {
    let o = org();
    let rule = |extra: Value| {
        let mut body = json!({"pattern": "main", "required_approvals": 0});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        o.api(&o.alice, "POST", "/protections", Some(body))
    };
    let r = rule(json!({"require_owners": true, "owners_override": "acme/nobody"}));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("owners_override"), "{}", r.body);
    let r = rule(json!({"require_owners": true, "owners_override": "other/leads"}));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(json!({"require_owners": true, "owners_override": "acme/leads"}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["require_owners"], true);
    assert_eq!(r.json()["owners_override"], "acme/leads");
    // A tier can ask for owners.
    let r = rule(
        json!({"tiers": [{"name": "secure", "changes": ["secrets"], "approvals": 1, "owners": true}]}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["tiers"][0]["owners"], true);
    assert_eq!(r.json()["require_owners"], false);
    assert_eq!(r.json()["owners_override"], Value::Null);
}

pub(crate) const APP: slath_tests::server::TestRepo = slath_tests::server::TestRepo {
    namespace: "acme",
    name: "app",
};

/// The owner files of the fixture: the root owned by dave, SQL files
/// anywhere by acme/dba only, generated files by nobody, web/ by carol
/// only, api/ by robo (a bot) and alice, inheriting the root.
const ROOT: &[u8] = br#"owners = ["dave"]
[[files]]
paths = ["**/*.sql"]
owners = ["acme/dba"]
inherit = false
[[files]]
paths = ["gen/**"]
exclude = true
"#;
const WEB: &[u8] = b"owners = [\"carol\"]\ninherit = false\n";
const API: &[u8] = b"owners = [\"robo\", \"alice\"]\n";

impl Org {
    pub fn token(&self, user: &str) -> String {
        create_token(
            &mut self.s.login(user, PASSWORD),
            user,
            &["repo:write", "mrs:write"],
        )
    }

    /// Opens a merge request for `branch` as `token` and waits for its
    /// first revision; its path under the repository.
    pub(crate) fn open(&self, token: &str, branch: &str) -> String {
        let r = self.api(
            token,
            "POST",
            "/merge-requests",
            Some(json!({"source_branch": branch, "title": branch})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        let path = format!("/merge-requests/{}", r.json()["number"]);
        crate::fork_merge_requests::eventually(&self.s, "no first revision", || {
            self.api(token, "GET", &path, None).json()["revisions"] == 1
        });
        path
    }

    pub(crate) fn mergeability(&self, path: &str) -> Value {
        self.api(&self.alice, "GET", &format!("{path}/mergeability"), None)
            .json()
    }

    pub(crate) fn approve(&self, token: &str, path: &str) {
        let r = self.api(
            token,
            "POST",
            &format!("{path}/reviews"),
            Some(json!({"verdict": "approve"})),
        );
        assert!(r.status < 300, "{}", r.body);
    }
}

/// Each area's name and state.
fn areas(m: &Value) -> Vec<(String, String)> {
    m["owners"]["areas"]
        .as_array()
        .unwrap_or_else(|| panic!("no owners in {m}"))
        .iter()
        .map(|a| {
            (
                a["area"].as_str().unwrap().to_owned(),
                a["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn owners_req(m: &Value) -> (String, String) {
    let r = m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "owners")
        .unwrap_or_else(|| panic!("no owners requirement in {m}"));
    (
        r["state"].as_str().unwrap().to_owned(),
        r["reason"].as_str().unwrap().to_owned(),
    )
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

/// A bot of alice's with write access to acme/app, its token.
pub(crate) fn robo(o: &Org) -> String {
    let (ok, out, err) = o.s.slath(
        &[
            "admin",
            "create-bot",
            "--owner",
            "alice",
            "--name",
            "robo",
            "--token-scopes",
            "repo:write,mrs:write",
            "--repo",
            "acme/app",
            "--output",
            "json",
        ],
        None,
    );
    assert!(ok, "{out}{err}");
    let r = o.api(
        &o.alice,
        "PUT",
        "/collaborators/robo",
        Some(json!({"role": "write"})),
    );
    assert!(r.status < 300, "{}", r.body);
    serde_json::from_str::<Value>(&out).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn conf_review_24_every_touched_area_needs_its_owners_for_every_tool() {
    use crate::facts::{with_jj_and_mixed, write};
    let o = org();
    let bob = o.token("bob");
    let carol = o.token("carol");
    let dave = o.token("dave");
    let robo = robo(&o);
    let r = o.api(
        &o.alice,
        "POST",
        "/protections",
        Some(
            json!({"pattern": "main", "required_approvals": 0, "require_owners": true,
                    "bots_count_as_approvers": true, "dismiss_stale_approvals": false,
                    "block_force_push": false}),
        ),
    );
    assert_eq!(r.status, 200, "{}", r.body);

    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = o.s.url(&APP);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    for (p, b) in [
        ("OWNERS.toml", ROOT),
        ("web/OWNERS.toml", WEB),
        ("api/OWNERS.toml", API),
        ("web/old.ts", b"old\n".as_slice()),
        ("README", b"app\n".as_slice()),
    ] {
        write(&w, p, b);
    }
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    git.ok(&w, &["switch", "-q", "-c", "git-stack"]);
    // First: web/ and a rename into api/; second: SQL, a generated file,
    // and the root's own area.
    write(&w, "web/app.ts", b"app\n");
    git.ok(&w, &["mv", "web/old.ts", "api/old.ts"]);
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "First"]);
    write(&w, "db/1.sql", b"create table a ();\n");
    write(&w, "gen/out.ts", b"generated\n");
    write(&w, "README", b"app, changed\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "Second"]);
    git.ok(&w, &["push", "-q", &url, "git-stack"]);

    let mut paths = Vec::new();
    for b in with_jj_and_mixed(d.path(), &url, "git-stack") {
        paths.push(o.open(&bob, &b));
    }
    let expected = pairs(&[
        ("web/", "waiting"),
        ("api/", "waiting"),
        ("/", "waiting"),
        ("/ **/*.sql", "waiting"),
    ]);
    for path in &paths {
        let m = o.mergeability(path);
        assert_eq!(areas(&m), expected, "{path}");
        assert!(!m["mergeable"].as_bool().unwrap());
        let gen_listed = m["owners"]["areas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["paths"].to_string().contains("gen/out.ts"));
        assert!(!gen_listed, "excluded files need no owner: {m}");
        // The bot's approval never counts, even where bots count.
        o.approve(&robo, path);
        assert_eq!(areas(&o.mergeability(path))[1].1, "waiting", "{path}");
        // dave owns the root and, by inheritance, api/.
        o.approve(&dave, path);
        let m = o.mergeability(path);
        assert_eq!(
            areas(&m),
            pairs(&[
                ("web/", "waiting"),
                ("api/", "met"),
                ("/", "met"),
                ("/ **/*.sql", "waiting"),
            ]),
            "{path}"
        );
        // carol owns web/ and, through acme/dba, the SQL files.
        o.approve(&carol, path);
        let m = o.mergeability(path);
        assert_eq!(owners_req(&m).0, "met", "{path}: {m}");
        assert_eq!(
            owners_req(&m).1,
            "Owners approved every touched area: web/ by carol; api/ by dave; / by dave; / **/*.sql by carol.",
            "{path}"
        );
    }

    // A new patch needs its owners again, though approvals otherwise stay.
    write(&w, "db/1.sql", b"create table b ();\n");
    git.ok(&w, &["commit", "-q", "-a", "--amend", "--no-edit"]);
    git.ok(&w, &["push", "-q", "-f", &url, "git-stack"]);
    crate::fork_merge_requests::eventually(&o.s, "no second revision", || {
        o.api(&o.alice, "GET", &paths[0], None).json()["revisions"] == 2
    });
    let m = o.mergeability(&paths[0]);
    assert_eq!(owners_req(&m).0, "unmet", "{m}");
}

#[test]
fn conf_review_24_overrides_unowned_paths_and_broken_files() {
    use crate::facts::write;
    let o = org();
    let bob = o.token("bob");
    let dave = o.token("dave");
    let r = o.api(
        &o.alice,
        "POST",
        "/protections",
        Some(
            json!({"pattern": "main", "required_approvals": 0, "require_owners": true,
                    "owners_override": "acme/leads"}),
        ),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = o.s.url(&APP);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "web/OWNERS.toml", WEB);
    write(&w, "bad/OWNERS.toml", b"owner = [\"carol\"]\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    let branch = |name: &str, file: &str| {
        git.ok(&w, &["switch", "-q", "-C", name, "main"]);
        write(&w, file, b"x\n");
        git.ok(&w, &["add", "-A"]);
        git.ok(&w, &["commit", "-q", "-m", name]);
        git.ok(&w, &["push", "-q", &url, name]);
    };
    // The override team's member meets web/, shown as an override.
    branch("web-change", "web/a.ts");
    let web = o.open(&bob, "web-change");
    o.approve(&dave, &web);
    let m = o.mergeability(&web);
    assert_eq!(
        owners_req(&m),
        (
            "met".to_owned(),
            "Owners approved every touched area: web/ by dave as an override (acme/leads)."
                .to_owned()
        )
    );
    assert_eq!(m["owners"]["areas"][0]["override_by"], json!(["dave"]));
    // The readiness card unfolds the areas.
    let page =
        o.s.login("alice", PASSWORD)
            .get(&format!("/acme/app{web}"))
            .body;
    assert!(
        page.contains("<code>web/</code>: approved by dave as an override · web/a.ts"),
        "{page}"
    );
    // The merge records the override in the ledger and the audit log.
    let head = o.api(&o.alice, "GET", &web, None).json()["head_oid"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = o.api(
        &o.alice,
        "POST",
        &format!("{web}/merge"),
        Some(json!({"strategy": "merge-commit", "expected_head_oid": head})),
    );
    assert!(r.status < 300, "{}", r.body);
    let ledger = o
        .api(&o.alice, "GET", &format!("{web}/ledger"), None)
        .json();
    let review = ledger
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "review")
        .unwrap_or_else(|| panic!("{ledger}"));
    assert_eq!(
        review["detail"]["owners_override"],
        json!({"team": "acme/leads", "areas": [{"area": "web/", "by": ["dave"]}]})
    );
    assert_eq!(
        o.s.db.query_one(
            "SELECT count(*)::text FROM audit_events WHERE action = 'mr.owners_override'"
        ),
        "1"
    );
    // Paths without an owner file need a maintainer: alice, not dave.
    branch("top-change", "top.txt");
    let top = o.open(&bob, "top-change");
    let m = o.mergeability(&top);
    assert_eq!(areas(&m), pairs(&[("unowned", "waiting")]));
    o.approve(&o.alice, &top);
    assert_eq!(owners_req(&o.mergeability(&top)).0, "met");
    // An owner file with errors blocks what it covers.
    branch("bad-change", "bad/x.txt");
    let bad = o.open(&bob, "bad-change");
    let m = o.mergeability(&bad);
    let (state, reason) = owners_req(&m);
    assert_eq!(state, "unmet");
    assert!(
        reason.starts_with("bad/OWNERS.toml has errors on the default branch: Unknown key"),
        "{reason}"
    );
    assert_eq!(areas(&m), pairs(&[("bad/", "blocking")]));
}

#[test]
fn conf_review_24_the_accountable_persons_approval_never_counts() {
    use crate::facts::write;
    let o = org();
    let robo = robo(&o);
    let dave = o.token("dave");
    let r = o.api(
        &o.alice,
        "POST",
        "/protections",
        Some(json!({"pattern": "main", "required_approvals": 0, "require_owners": true})),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = o.s.url(&APP);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    write(&w, "OWNERS.toml", ROOT);
    write(&w, "api/OWNERS.toml", API);
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    // The bot's merge request: alice owns the bot, so she answers for it.
    git.ok(&w, &["switch", "-q", "-c", "api-change"]);
    write(&w, "api/x.ts", b"x\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "api"]);
    let (scheme, rest) = url.split_once("://").unwrap();
    let host = rest.split_once('@').unwrap().1;
    git.ok(
        &w,
        &[
            "push",
            "-q",
            &format!("{scheme}://robo:{robo}@{host}"),
            "api-change",
        ],
    );
    let path = o.open(&robo, "api-change");
    // alice owns api/, but her approval doesn't count for her bot's work.
    o.approve(&o.alice, &path);
    let m = o.mergeability(&path);
    assert_eq!(areas(&m), pairs(&[("api/", "waiting")]), "{m}");
    // dave owns api/ through the root.
    o.approve(&dave, &path);
    assert_eq!(owners_req(&o.mergeability(&path)).0, "met");
}

#[test]
fn conf_review_24_owners_of_new_areas_are_asked_to_review() {
    use crate::facts::write;
    let o = org();
    o.s.create_user("erin", PASSWORD, false);
    let bob = o.token("bob");
    let git = slath_tests::server::GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let url = o.s.url(&APP);
    git.ok(&w, &["init", "-q", "-b", "main"]);
    // erin has no access, bob is the author: neither is asked.
    write(&w, "OWNERS.toml", b"owners = [\"dave\"]\n");
    write(
        &w,
        "web/OWNERS.toml",
        b"owners = [\"carol\", \"acme/dba\", \"erin\", \"bob\"]\n",
    );
    write(
        &w,
        "api/OWNERS.toml",
        b"owners = [\"alice\"]\ninherit = false\n",
    );
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "init"]);
    git.ok(&w, &["push", "-q", &url, "main"]);
    git.ok(&w, &["switch", "-q", "-c", "topic"]);
    write(&w, "web/a.ts", b"a\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "web"]);
    git.ok(&w, &["push", "-q", &url, "topic"]);
    // No protection asks for owners: requests come from the files alone.
    let path = o.open(&bob, "topic");
    let reviewers = |o: &Org| -> Vec<String> {
        let names = o.s.db.query_one(
            "SELECT coalesce(string_agg(name, ',' ORDER BY name), '') FROM (
                SELECT COALESCE(un.name::text, tn.name::text || '/' || t.name::text) AS name
                FROM mr_reviewers r
                LEFT JOIN users u ON u.id = r.user_id
                LEFT JOIN namespaces un ON un.id = u.namespace_id
                LEFT JOIN teams t ON t.id = r.team_id
                LEFT JOIN organizations g ON g.id = t.org_id
                LEFT JOIN namespaces tn ON tn.id = g.namespace_id
                WHERE r.state = 'requested') x",
        );
        names
            .split(',')
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect()
    };
    crate::fork_merge_requests::eventually(&o.s, "owners not asked", || reviewers(&o).len() == 3);
    assert_eq!(reviewers(&o), ["acme/dba", "carol", "dave"]);
    // A revision that touches web/ again and api/ newly asks only api/'s.
    write(&w, "web/b.ts", b"b\n");
    write(&w, "api/x.rs", b"x\n");
    git.ok(&w, &["add", "-A"]);
    git.ok(&w, &["commit", "-q", "-m", "more"]);
    git.ok(&w, &["push", "-q", &url, "topic"]);
    crate::fork_merge_requests::eventually(&o.s, "api/ owners not asked", || {
        reviewers(&o).len() == 4
    });
    assert_eq!(reviewers(&o), ["acme/dba", "alice", "carol", "dave"]);
    let page =
        o.s.login("alice", PASSWORD)
            .get(&format!("/acme/app{path}"))
            .body;
    assert!(
        page.contains("requested a review from alice as an owner"),
        "{page}"
    );
}
