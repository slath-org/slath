// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! IDs of another repository (RBAC-02): on every route that takes an ID,
//! the ID of something in a repository the person can't read answers as one
//! that never existed, and changes nothing. The same holds for a review
//! thread or comment of another merge request in the same repository.
//!
//! Guards against Gitea GHSA-wgx7-537g-xfrg and Forgejo CVE-2023-49946.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slath_http::routes::route_table;
use slath_tests::http::{Client, Resp, create_repo, create_token, csrf_token, multipart, submit};
use slath_tests::server::{GitClient, PASSWORD, TestServer};
use slath_tests::sshd::keygen;

const SCOPES: [&str; 4] = ["repo:write", "mrs:write", "issues:write", "reports:write"];

/// An ID that nothing has.
const NEVER: &str = "0192f1a2-3b4c-7d5e-8f60-718293a4b5c6";

/// Every kind of thing that a route takes the ID of, and some that none
/// does.
const KINDS: [&str; 24] = [
    "attachments",
    "branch_protections",
    "ci_caches",
    "comments",
    "context_records",
    "issues",
    "labels",
    "merge_requests",
    "milestones",
    "mr_changes",
    "mr_reviews",
    "mr_saved_views",
    "mr_thread_comments",
    "mr_threads",
    "releases",
    "report_comments",
    "report_files",
    "reports",
    "runners",
    "secret_rejections",
    "ssh_keys",
    "tag_rules",
    "webhook_deliveries",
    "webhooks",
];

struct World {
    s: TestServer,
    /// Each person's token.
    tokens: BTreeMap<&'static str, String>,
    _dir: tempfile::TempDir,
}

impl World {
    /// alice/priv (private) and mallory/pub (public), each with one of
    /// everything that has an ID, and two merge requests.
    fn start() -> Self {
        let s = TestServer::start_full(
            &[],
            "[webhooks]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n[ci]\nenabled = true\n",
        );
        // It answers, so that no delivery is tried again during a test.
        let (hook, _) = crate::webhooks::receiver(vec![200]);
        let git = GitClient::new();
        let dir = tempfile::tempdir().unwrap();
        let mut tokens = BTreeMap::new();
        for (who, repo, visibility) in [("alice", "priv", "private"), ("mallory", "pub", "public")]
        {
            s.create_user(who, PASSWORD, false);
            let mut web = s.login(who, PASSWORD);
            create_repo(&mut web, who, repo, visibility);
            let token = create_token(&mut web, "all", &SCOPES);
            let w = dir.path().join(who);
            std::fs::create_dir(&w).unwrap();
            git.ok(&w, &["init", "-q", "-b", "main"]);
            let url = format!("http://git:{token}@{}/{who}/{repo}.git", s.addr);
            let commit = |branch: &str, text: &str| {
                std::fs::write(w.join(format!("{branch}.txt")), text).unwrap();
                git.ok(&w, &["add", "-A"]);
                git.ok(&w, &["commit", "-q", "-m", branch]);
            };
            for branch in ["main", "one", "two"] {
                if branch != "main" {
                    git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
                }
                commit(branch, &format!("{who} {branch}\n"));
                git.ok(&w, &["push", "-q", &url, branch]);
            }
            git.ok(&w, &["push", "-q", &url, "main:refs/tags/v1"]);
            // A push that's refused for a secret leaves its findings.
            git.ok(&w, &["switch", "-q", "-c", "leak", "main"]);
            let (_, secret) = slath_core::secret_scan::samples()
                .into_iter()
                .find(|(rule, _)| *rule == "github-token")
                .unwrap();
            commit("leak", &secret);
            git.fails(&w, &["push", "-q", &url, "leak"]);
            let keys = [1, 2].map(|n| keygen(dir.path(), &format!("key-{who}-{n}")).1);
            seed(&s, &mut web, (who, repo), &token, &keys, hook);
            tokens.insert(who, token);
        }
        settled(&s);
        Self {
            s,
            tokens,
            _dir: dir,
        }
    }
}

fn seed(
    s: &TestServer,
    web: &mut Client,
    (who, repo): (&str, &str),
    token: &str,
    keys: &[String],
    hook: u16,
) {
    let call = |method: &str, path: &str, body: Value| -> Value {
        let path = format!("/api/v1/repos/{who}/{repo}{path}");
        let r = s.client().api(method, &path, Some(token), Some(&body));
        assert!(r.status < 300, "{method} {path}: {} {}", r.status, r.body);
        serde_json::from_str(&r.body).unwrap_or(Value::Null)
    };
    let secret = format!("a secret of {who}");
    for branch in ["one", "two"] {
        let body = json!({"source_branch": branch, "title": secret});
        let n = call("POST", "/merge-requests", body)["number"].clone();
        let mr = format!("/merge-requests/{n}");
        let start = Instant::now();
        loop {
            let path = format!("/api/v1/repos/{who}/{repo}{mr}");
            if s.client().api("GET", &path, Some(token), None).json()["revisions"] == 1 {
                break;
            }
            assert!(start.elapsed().as_secs() < 30, "no revision\n{}", s.log());
            std::thread::sleep(Duration::from_millis(100));
        }
        // Two of what more than one route deletes.
        for _ in 0..2 {
            let comment = json!({"body": secret});
            call("POST", &format!("{mr}/comments"), comment);
        }
        let line = json!({"body": secret, "path": format!("{branch}.txt"), "line_start": 1});
        call("POST", &format!("{mr}/threads"), line);
        let review = json!({"verdict": "comment", "body": secret});
        call("POST", &format!("{mr}/reviews"), review);
    }
    let n = call("POST", "/issues", json!({"title": secret}))["number"].clone();
    call(
        "POST",
        &format!("/issues/{n}/comments"),
        json!({"body": secret}),
    );
    call(
        "POST",
        "/labels",
        json!({"name": secret, "color": "#112233"}),
    );
    call("POST", "/milestones", json!({"title": secret}));
    let url = format!("http://127.0.0.1:{hook}/");
    let body = json!({"url": url, "events": ["push"], "secret": secret});
    let id = call("POST", "/webhooks", body)["id"].clone();
    call(
        "POST",
        &format!("/webhooks/{}/ping", id.as_str().unwrap()),
        json!({}),
    );
    for pattern in ["one", "two"] {
        call("POST", "/protections", json!({"pattern": pattern}));
        call("POST", "/tag-rules", json!({"pattern": pattern}));
    }
    call("POST", "/releases", json!({"tag": "v1", "notes": secret}));
    for key in keys {
        call("POST", "/keys", json!({"title": secret, "key": key}));
    }
    let token_of = call("POST", "/ci/runners/registration-token", json!({}));
    let runner = json!({"token": token_of["token"], "name": secret, "version": "0.5.0",
        "os": "linux", "arch": "x86_64", "labels": ["linux"], "mode": "container"});
    let r = s.client().api_with(
        "POST",
        "/api/runner/v1/register",
        None,
        Some(&runner),
        &[("slath-runner-protocol", "1")],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    s.db.execute(&format!(
        "INSERT INTO ci_caches (id, repo_id, trust, ref, key, version, sha256, size_bytes)
         SELECT uuidv7(), id, 'trusted', 'refs/heads/main', '{secret}', repeat('a', 64),
                repeat('b', 64), 1 FROM repositories WHERE name = '{repo}'"
    ));
    let record = json!({"schema": "slath-context/1", "agent": {"name": "a", "model": "m", "tool": "t"},
        "summary": {"intent": secret, "outcome": "Done", "open_items": []}});
    call("POST", "/context-records", record);

    call("PATCH", "", json!({"private_reports": true}));
    let report = call("POST", "/reports", json!({"title": secret, "body": secret}));
    let report = format!("/reports/{}", report["id"].as_str().unwrap());
    call(
        "POST",
        &format!("{report}/comments"),
        json!({"body": secret}),
    );

    for to in ["/attachments", &format!("{report}/files")] {
        let (kind, body) = multipart(&[("file", Some("x.txt"), secret.as_bytes())]);
        let auth = format!("Bearer {token}");
        let r = s.client().request(
            "POST",
            &format!("/api/v1/repos/{who}/{repo}{to}"),
            &[("authorization", &auth)],
            Some((&kind, body)),
        );
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let list = format!("/{who}/{repo}/merge-requests");
    let r = submit(
        web,
        &format!("{list}?state=open"),
        &format!("{list}/views"),
        &[("name", &secret), ("query", "state=open")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
}

/// Waits until no job or delivery is left that changes rows.
fn settled(s: &TestServer) {
    let start = Instant::now();
    while s.db.query_one(
        "SELECT ((SELECT count(*) FROM jobs WHERE state IN ('ready', 'running') AND run_at <= now())
           + (SELECT count(*) FROM webhook_deliveries WHERE finished_at IS NULL))::text",
    ) != "0"
    {
        assert!(start.elapsed().as_secs() < 60, "jobs still wait\n{}", s.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// For each table that has rows of `who`'s repository, or rows that belong
/// to such rows: their IDs, and everything they hold as one text.
fn rows(s: &TestServer, who: &str) -> BTreeMap<String, (BTreeSet<String>, String)> {
    let list = |sql: &str| -> Vec<String> {
        let sql = format!("SELECT coalesce(string_agg(x, E'\\x01'), '') FROM ({sql}) t(x)");
        let all = s.db.query_one(&sql);
        all.split('\x01')
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    // child table, column, parent table, and whether the child has an ID.
    let keys: Vec<Vec<String>> = list(
        "SELECT concat_ws(' ', c.conrelid::regclass, a.attname, c.confrelid::regclass,
                EXISTS (SELECT 1 FROM pg_attribute i WHERE i.attrelid = c.conrelid
                         AND i.attname = 'id' AND i.atttypid = 'uuid'::regtype))
           FROM pg_constraint c
           JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1]
          WHERE c.contype = 'f' AND cardinality(c.conkey) = 1 AND a.atttypid = 'uuid'::regtype",
    )
    .iter()
    .map(|l| l.split(' ').map(ToOwned::to_owned).collect())
    .collect();
    let repo = list(&format!(
        "SELECT r.id::text FROM repositories r JOIN namespaces n ON n.id = r.namespace_id
          WHERE n.name = '{who}'"
    ));
    let mut ids = BTreeMap::from([("repositories".to_owned(), BTreeSet::from_iter(repo))]);
    let mut all: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut left = vec!["repositories".to_owned()];
    while let Some(parent) = left.pop() {
        let quoted: Vec<String> = ids[&parent].iter().map(|id| format!("'{id}'")).collect();
        let quoted = quoted.join(",");
        // One query for all children: table, ID, and the whole row.
        let children: Vec<String> = keys
            .iter()
            .filter(|k| k[2] == parent)
            .map(|k| {
                let (child, column) = (&k[0], &k[1]);
                let id = if k[3] == "t" { "x.id::text" } else { "''" };
                format!(
                    "SELECT '{child}' || E'\\x02' || {id} || E'\\x02' || x::text
                       FROM {child} x WHERE x.{column} IN ({quoted})"
                )
            })
            .collect();
        if children.is_empty() {
            continue;
        }
        for row in list(&children.join(" UNION ALL ")) {
            let mut parts = row.splitn(3, '\x02');
            let (child, id) = (parts.next().unwrap(), parts.next().unwrap());
            let text = parts.next().unwrap().to_owned();
            all.entry(child.to_owned()).or_default().insert(text);
            if !id.is_empty()
                && ids
                    .entry(child.to_owned())
                    .or_default()
                    .insert(id.to_owned())
                && !left.iter().any(|t| t == child)
            {
                left.push(child.to_owned());
            }
        }
    }
    all.into_iter()
        .map(|(table, rows)| {
            let text = rows.into_iter().collect::<Vec<_>>().join("\n");
            let ids = ids.remove(&table).unwrap_or_default();
            (table, (ids, text))
        })
        .collect()
}

/// What `who`'s repository holds, without the IDs.
fn stored(s: &TestServer, who: &str) -> String {
    settled(s);
    let mut all = String::new();
    for (table, (_, text)) in rows(s, who) {
        all.push_str(&format!("{table}: {text}\n"));
    }
    all
}

/// `r` as compared between two IDs: status, and the body without what
/// differs in every response, which is the address and the ID it was asked
/// for, the request's ID, and the nonce and token of a page.
fn shown(r: &Resp, path: &str, id: &str) -> (u16, String) {
    let mut body = r.body.replace(path, "PATH").replace(id, "ID");
    for from in ["nonce=\"", "name=\"_csrf\" value=\""] {
        let mut parts = body.split(from);
        let mut out = parts.next().unwrap_or_default().to_owned();
        for p in parts {
            out.push_str(from);
            out.push_str(p.find('"').map_or(p, |end| &p[end..]));
        }
        body = out;
    }
    let mut out = String::new();
    for word in body.split_inclusive(|c: char| !c.is_ascii_hexdigit()) {
        let hex = word.trim_end_matches(|c: char| !c.is_ascii_hexdigit());
        if hex.len() == 32 {
            out.push_str("REQUEST");
            out.push_str(&word[hex.len()..]);
        } else {
            out.push_str(word);
        }
    }
    (r.status, out)
}

/// Both statuses, and the text around the first difference.
fn difference(got: &(u16, String), missing: &(u16, String)) -> String {
    let at = got
        .1
        .chars()
        .zip(missing.1.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let around = |s: &str| -> String { s.chars().skip(at.saturating_sub(60)).take(160).collect() };
    format!(
        "{} {:?} instead of {} {:?}",
        got.0,
        around(&got.1),
        missing.0,
        around(&missing.1)
    )
}

/// The IDs of what has things with IDs of their own.
struct Outer {
    hook: String,
    report: String,
}

impl Outer {
    fn among(ids: &[(String, String)]) -> Self {
        let first = |kind: &str| ids.iter().find(|(t, _)| t == kind).unwrap().1.clone();
        Self {
            hook: first("webhooks"),
            report: first("reports"),
        }
    }

    /// The one that `template` names before the ID it's asked for.
    fn of(&self, template: &str) -> Option<&str> {
        if template.contains("{delivery}") {
            Some(&self.hook)
        } else if template.contains("{comment}") || template.contains("{file}") {
            Some(&self.report)
        } else {
            None
        }
    }
}

/// mallory, who sends IDs to the routes of their own repository.
struct Caller<'a> {
    s: &'a TestServer,
    token: &'a str,
    web: Client,
    csrf: String,
    issue: String,
}

impl<'a> Caller<'a> {
    fn new(w: &'a World) -> Self {
        let mut web = w.s.login("mallory", PASSWORD);
        let csrf = csrf_token(&web.get("/-/settings/profile").body).unwrap();
        let issue = w.s.db.query_one(
            "SELECT i.number::text FROM issues i JOIN repositories r ON r.id = i.repo_id
               JOIN namespaces n ON n.id = r.namespace_id WHERE n.name = 'mallory'",
        );
        Self {
            s: &w.s,
            token: &w.tokens["mallory"],
            web,
            csrf,
            issue,
        }
    }

    /// What `template` answers for `id`, which can be of something below
    /// `outer`.
    fn ask(&mut self, method: &str, template: &str, outer: &Outer, id: &str) -> (u16, String) {
        let outer = outer.of(template).unwrap_or(id);
        let path = template
            .replace("{ns}", "mallory")
            .replace("{repo}", "pub")
            .replace("{number}", "1")
            .replace(
                "{n}",
                if template.contains("/issues/") {
                    &self.issue
                } else {
                    "1"
                },
            )
            .replace("{id}", outer)
            .replace("{delivery}", id)
            .replace("{comment}", id)
            .replace("{file}", id)
            .replace("{name}", "x.txt")
            .replace("{op}", "delete");
        assert!(!path.contains('{'), "{template}");
        let r = if template.starts_with("/api/") {
            let body = json!({"body": "changed", "title": "changed", "resolved": true,
                "url": "http://127.0.0.1:9/", "pattern": "x"});
            let body = (method != "GET").then_some(&body);
            self.s.client().api(method, &path, Some(self.token), body)
        } else if method == "GET" {
            self.web.get(&path)
        } else {
            let fields = [
                ("_csrf", self.csrf.as_str()),
                ("body", "changed"),
                ("name", "changed"),
                ("title", "changed"),
                ("color", "#445566"),
                ("do", "enable"),
            ];
            self.web.post_form(&path, &fields)
        };
        shown(&r, &path, id)
    }
}

fn methods(template: &str) -> &'static [&'static str] {
    if template.starts_with("/api/") {
        &["GET", "POST", "PUT", "PATCH", "DELETE"]
    } else {
        &["GET", "POST"]
    }
}

#[test]
fn conf_rbac_02_foreign_ids_show_and_change_nothing() {
    let w = World::start();
    // The IDs of a person's things. Comments are of a merge request or an
    // issue, and a change is named by another ID than its row's.
    let ids = |who: &str, of_a_kind: usize| -> Vec<(String, String)> {
        let rows = rows(&w.s, who);
        let mut found = Vec::new();
        for kind in KINDS {
            let some = rows.get(kind).map(|(ids, _)| ids.iter());
            let some = some.unwrap_or_else(|| panic!("{who} has no {kind}"));
            let some = some.take(if kind == "comments" { 9 } else { of_a_kind });
            found.extend(some.map(|id| (kind.to_owned(), id.clone())));
        }
        let change = w.s.db.query_one(&format!(
            "SELECT min(c.display_id) FROM mr_changes c JOIN merge_requests m ON m.id = c.mr_id
               JOIN repositories r ON r.id = m.repo_id JOIN namespaces n ON n.id = r.namespace_id
              WHERE n.name = '{who}' AND m.number = 1"
        ));
        found.push(("change".to_owned(), change));
        found
    };
    let (foreign, own) = (ids("alice", 1), ids("mallory", 9));
    let (outer_foreign, outer_own) = (Outer::among(&foreign), Outer::among(&own));
    let before = stored(&w.s, "alice");
    let mut templates: Vec<&str> = route_table()
        .into_iter()
        .map(|(t, _)| t)
        .filter(|t| t.starts_with("/{ns}/{repo}") || t.starts_with("/api/v1/repos/{ns}/{repo}"))
        .filter(|t| t.contains("{id}") || t.contains("{delivery}"))
        .collect();
    assert!(templates.len() >= 38, "{templates:?}");

    let failures: Vec<String> = std::thread::scope(|t| {
        let parts: Vec<_> = templates
            .chunks(templates.len().div_ceil(4))
            .map(|part| {
                let (w, foreign) = (&w, &foreign);
                let (outer_own, outer_foreign) = (&outer_own, &outer_foreign);
                t.spawn(move || {
                    let mut c = Caller::new(w);
                    let mut failures = Vec::new();
                    for template in part {
                        for method in methods(template) {
                            let missing = c.ask(method, template, outer_own, NEVER);
                            assert!(
                                missing.0 != 429 && missing.0 < 500,
                                "{method} {template}: {missing:?}"
                            );
                            // A route without this method doesn't look at IDs.
                            let some = if missing.0 == 405 { 1 } else { foreign.len() };
                            for (table, id) in foreign.iter().take(some) {
                                let mut check = |outer: &Outer| {
                                    let got = c.ask(method, template, outer, id);
                                    if got != missing {
                                        failures.push(format!(
                                            "{method} {template} with an ID of {table}: {}",
                                            difference(&got, &missing)
                                        ));
                                    }
                                };
                                check(outer_own);
                                if outer_own.of(template).is_some() {
                                    check(outer_foreign);
                                }
                            }
                        }
                    }
                    failures
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(stored(&w.s, "alice"), before, "alice's data changed");

    // With an ID of their own repository, each route answers otherwise, so
    // it was the ID that the answers above are about. Deletions come last,
    // after what only removes a part or turns a thing into another.
    let removes = |t: &str| t.contains("remove") || t.ends_with("/reports/{id}/publish");
    let deletes = |t: &str| t.contains("delete") || t.contains("{op}");
    templates.sort_by_key(|t| (deletes(t), removes(t)));
    let mut c = Caller::new(&w);
    let (mut late, mut same) = (Vec::new(), Vec::new());
    let mut differs = |template: &str, methods: &[&str]| {
        methods.iter().any(|method| {
            let missing = c.ask(method, template, &outer_own, NEVER);
            missing.0 != 405
                && own
                    .iter()
                    .any(|(_, id)| c.ask(method, template, &outer_own, id) != missing)
        })
    };
    for template in templates {
        let (delete, rest): (Vec<&str>, Vec<&str>) =
            methods(template).iter().partition(|m| **m == "DELETE");
        if !differs(template, &rest) {
            late.push((template, delete));
        }
    }
    for (template, delete) in late {
        if !differs(template, &delete) {
            same.push(template);
        }
    }
    assert!(same.is_empty(), "these never find anything: {same:#?}");
}

/// A thread or comment is reached only through its own merge request.
#[test]
fn conf_rbac_02_threads_and_comments_belong_to_one_merge_request() {
    let w = World::start();
    let before = stored(&w.s, "alice");
    let token = &w.tokens["alice"];
    let mut web = w.s.login("alice", PASSWORD);
    let csrf = csrf_token(&web.get("/-/settings/profile").body).unwrap();
    let api = |method: &str, path: &str, body: Option<Value>| {
        let path = format!("/api/v1/repos/alice/priv/merge-requests{path}");
        w.s.client().api(method, &path, Some(token), body.as_ref())
    };
    let threads = api("GET", "/2/threads", None).json();
    let thread = threads[0].clone();
    let id = thread["id"].as_str().unwrap().to_owned();
    let comment = thread["comments"][0]["id"].as_str().unwrap().to_owned();
    for (method, path, body) in [
        (
            "POST",
            format!("/1/threads/{id}/comments"),
            json!({"body": "x"}),
        ),
        (
            "PATCH",
            format!("/1/threads/{id}"),
            json!({"resolved": true}),
        ),
        ("PUT", format!("/1/threads/{id}/addressed"), json!({})),
        ("DELETE", format!("/1/threads/{id}/addressed"), json!({})),
    ] {
        let r = api(method, &path, Some(body));
        assert_eq!(r.status, 404, "{method} {path}: {}", r.body);
    }
    for path in [
        format!("threads/{id}/comments"),
        format!("threads/{id}/resolve"),
        format!("threads/{id}/lesson"),
        format!("comments/{comment}/edit"),
        format!("comments/{comment}/delete"),
        format!("comments/{comment}/hide"),
    ] {
        let r = web.post_form(
            &format!("/alice/priv/merge-requests/1/{path}"),
            &[("_csrf", &csrf), ("body", "changed"), ("resolved", "true")],
        );
        assert_eq!(r.status, 404, "{path}: {}", r.body);
    }
    assert_eq!(stored(&w.s, "alice"), before);
}
