// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI involvement (AGENT-20): what Slath saw (a bot's push, a work order's
//! task token, commits Slath wrote for a bot) and what is claimed (commit
//! trailers) are kept apart, are exact on a fixed corpus, and are the same
//! for Git-made, jj-made, and mixed stacks. A link in a trailer is never
//! fetched.

use std::path::Path;

use serde_json::{Value, json};

use crate::jj::{Jj, jj_binaries};
use crate::work_orders::{World, claimed_with, url_with, wait_revisions};

/// The trailer corpus: each message, and the trailers it claims as
/// `(key, value, agent)`.
/// A trailer as `(key, value, agent)`.
type Claim = (&'static str, &'static str, Option<&'static str>);

const CORPUS: &[(&str, &[Claim])] = &[
    (
        "Add the parser\n\nCo-authored-by: Claude <noreply@anthropic.com>\nCo-authored-by: Bob <bob@example.com>\nSigned-off-by: Alice <alice@example.org>\n",
        &[(
            "Co-authored-by",
            "Claude <noreply@anthropic.com>",
            Some("Claude"),
        )],
    ),
    (
        "Test the parser\n\nAssisted-by: an editor plugin\nai-used-for: tests\nMade-with: Cursor\n",
        &[
            ("Assisted-by", "an editor plugin", None),
            ("AI-used-for", "tests", None),
            ("Made-with", "Cursor", None),
        ],
    ),
    (
        "Document it\n\nGenerated-by: in the body, not a trailer\n\nCo-authored-by: Copilot <198982749+Copilot@users.noreply.github.com>\nEntire-Checkpoint: 0a1b2c3d\n",
        &[
            (
                "Co-authored-by",
                "Copilot <198982749+Copilot@users.noreply.github.com>",
                Some("GitHub Copilot"),
            ),
            ("Entire-Checkpoint", "0a1b2c3d", None),
        ],
    ),
    (
        "Plain commit\n\nReviewed-by: Carol <carol@example.org>\n",
        &[],
    ),
];

fn involvement(w: &World, token: &str, n: i64, commit: Option<&str>) -> Value {
    let q = commit.map(|c| format!("?commit={c}")).unwrap_or_default();
    let r = w.api(
        token,
        "GET",
        &format!("/merge-requests/{n}/involvement{q}"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

fn open(w: &World, token: &str, branch: &str) -> i64 {
    let r = w.api(
        token,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": branch, "title": format!("From {branch}")})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let n = r.json()["number"].as_i64().unwrap();
    wait_revisions(w, n, 1);
    n
}

/// Commits the corpus on `branch` from `main` in `p`, one commit each.
fn commit_corpus(git: &slath_tests::server::GitClient, p: &Path, branch: &str) {
    git.ok(p, &["switch", "-q", "-C", branch, "main"]);
    for (i, (msg, _)) in CORPUS.iter().enumerate() {
        std::fs::write(p.join(format!("{branch}-{i}")), "x\n").unwrap();
        git.ok(p, &["add", "-A"]);
        git.ok(p, &["commit", "-q", "-m", msg]);
    }
}

/// The claimed trailers as `(key, value, agent)`, without commit IDs.
fn claims(v: &Value) -> Vec<(String, String, Option<String>)> {
    v["claimed"]["trailers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["key"].as_str().unwrap().to_owned(),
                t["value"].as_str().unwrap().to_owned(),
                t["agent"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

fn expected() -> Vec<(String, String, Option<String>)> {
    CORPUS
        .iter()
        .flat_map(|(_, t)| t.iter())
        .map(|(k, v, a)| ((*k).to_owned(), (*v).to_owned(), a.map(str::to_owned)))
        .collect()
}

#[test]
fn conf_agent_20_trailers_are_claims_exact_on_the_corpus_for_git_jj_and_mixed_stacks() {
    let w = World::start();
    let (_, _task, git, dir) = claimed_with(&w, json!({}));
    let p = dir.path();
    let url = w.s.url(&slath_tests::server::DEMO);
    commit_corpus(&git, p, "claims");
    git.ok(p, &["push", "-q", &url, "claims"]);
    let mut branches = vec!["claims".to_owned()];
    // The same trailers, rewritten by jj: only the top commit
    // (`mixed-claims`), and every one (`jj-claims`).
    if let Some((version, bin)) = jj_binaries().into_iter().last() {
        let jj = Jj::new(&version, &bin);
        let j = p.join("jj");
        jj.ok(p, &["git", "clone", &url, j.to_str().unwrap()]);
        jj.ok(&j, &["bookmark", "track", "claims@origin"]);
        // jj's own message: the subject marked, the trailers kept.
        let jj_msg = |i: usize| {
            let (subject, rest) = CORPUS[i].0.split_once("\n\n").unwrap();
            format!("{subject} (jj)\n\n{}", rest.trim_end())
        };
        let count = CORPUS.len();
        let rev = |i: usize| format!("claims{}", "-".repeat(count - 1 - i));
        for i in 0..count {
            jj.ok(&j, &["describe", "-r", &rev(i), "-m", &jj_msg(i)]);
        }
        jj.ok(&j, &["bookmark", "create", "jj-claims", "-r", "claims"]);
        jj.ok(&j, &["git", "push", "--bookmark", "jj-claims"]);
        // A fresh clone rewrites only the top commit.
        let m = p.join("jj-mixed");
        jj.ok(p, &["git", "clone", &url, m.to_str().unwrap()]);
        jj.ok(&m, &["bookmark", "track", "claims@origin"]);
        jj.ok(&m, &["describe", "-r", "claims", "-m", &jj_msg(count - 1)]);
        jj.ok(&m, &["bookmark", "create", "mixed-claims", "-r", "claims"]);
        jj.ok(&m, &["git", "push", "--bookmark", "mixed-claims"]);
        branches.extend(["jj-claims".to_owned(), "mixed-claims".to_owned()]);
    }
    let mut first = None;
    for b in &branches {
        let n = open(&w, &w.alice, b);
        first.get_or_insert(n);
        let v = involvement(&w, &w.bob, n, None);
        assert_eq!(claims(&v), expected(), "{b}");
        // A person pushed it: nothing is observed.
        assert_eq!(
            v["observed"],
            json!({"commits": [], "context_records": 0}),
            "{b}"
        );
        assert_eq!(v["incomplete"], json!([]));
        // Each change version has its own commit's trailers.
        let stack = w
            .api(&w.alice, "GET", &format!("/merge-requests/{n}/stack"), None)
            .json();
        let entries = stack["entries"].as_array().unwrap();
        assert_eq!(entries.len(), CORPUS.len(), "{b}");
        for (e, (_, want)) in entries.iter().zip(CORPUS) {
            let c = e["commit_oid"].as_str().unwrap();
            let one = involvement(&w, &w.bob, n, Some(c));
            assert_eq!(claims(&one).len(), want.len(), "{b} {c}");
            assert!(
                one["claimed"]["trailers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["commit"] == c)
            );
        }
    }
    // Readers see it; others don't know the merge request exists.
    let path = format!("/merge-requests/{}/involvement", first.unwrap());
    let r = w.api(&w.carol, "GET", &path, None);
    assert_eq!(r.status, 200, "{}", r.body);
    let outsider = crate::work_orders::token(&w.s, "dave", &["repo:read"]);
    let r = w.api(&outsider, "GET", &path, None);
    assert_eq!(r.status, 404, "{}", r.body);
}

#[test]
fn conf_agent_20_bot_pushes_work_orders_and_slath_written_commits_are_observed() {
    let w = World::start();
    let (_, task, git, dir) = claimed_with(&w, json!({}));
    let p = dir.path();
    // The task token pushes a commit to its order's branch.
    git.ok(p, &["switch", "-q", "wo/1/fix"]);
    std::fs::write(p.join("parser.rs"), "fn parse() {}\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Parse"]);
    git.ok(p, &["push", "-q", &url_with(&w, &task), "wo/1/fix"]);
    let order_mr = open(&w, &task, "wo/1/fix");
    let v = involvement(&w, &w.bob, order_mr, None);
    let head = git.ok(p, &["rev-parse", "HEAD"]).trim().to_owned();
    let commits = v["observed"]["commits"].as_array().unwrap();
    // The branch's first commit came in alice's setup push; only the task
    // token's commit is the bot's.
    assert_eq!(
        commits,
        &vec![json!({"commit": head, "bot": "claimer", "order": 1, "written_by_slath": false})]
    );
    assert_eq!(v["claimed"]["trailers"], json!([]));

    // The bot's own token pushes a branch; Slath rebases it for the bot.
    git.ok(p, &["switch", "-q", "-C", "agent-topic", "main"]);
    std::fs::write(p.join("agent.txt"), "a\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Agent work"]);
    git.ok(p, &["push", "-q", &url_with(&w, &w.agent), "agent-topic"]);
    let pushed = git.ok(p, &["rev-parse", "HEAD"]).trim().to_owned();
    let n = open(&w, &w.agent, "agent-topic");
    let v = involvement(&w, &w.alice, n, None);
    assert_eq!(
        v["observed"]["commits"],
        json!([{"commit": pushed, "bot": "agent", "order": null, "written_by_slath": false}])
    );
    // main moves; the bot asks Slath to rebase its branch.
    git.ok(p, &["switch", "-q", "main"]);
    std::fs::write(p.join("main.txt"), "m\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Move main"]);
    git.ok(
        p,
        &["push", "-q", &w.s.url(&slath_tests::server::DEMO), "main"],
    );
    let r = w.api(
        &w.agent,
        "POST",
        &format!("/merge-requests/{n}/update-branch"),
        Some(json!({"method": "rebase"})),
    );
    assert!(r.status < 300, "{}", r.body);
    wait_revisions(&w, n, 2);
    let v = involvement(&w, &w.alice, n, None);
    let c = &v["observed"]["commits"].as_array().unwrap()[..];
    assert_eq!(c.len(), 1, "{v}");
    assert_ne!(c[0]["commit"], json!(pushed));
    assert_eq!(c[0]["bot"], "agent");
    assert_eq!(c[0]["written_by_slath"], true);
    // A person's rebase writes nothing for a bot.
    let own = open(&w, &w.alice, "topic");
    let r = w.api(
        &w.alice,
        "POST",
        &format!("/merge-requests/{own}/update-branch"),
        Some(json!({"method": "rebase"})),
    );
    assert!(r.status < 300, "{}", r.body);
    wait_revisions(&w, own, 2);
    assert_eq!(
        involvement(&w, &w.alice, own, None)["observed"]["commits"],
        json!([])
    );
}

#[test]
fn conf_agent_20_trailer_links_are_shown_and_never_fetched() {
    let w = World::start();
    let (_, _task, git, dir) = claimed_with(&w, json!({}));
    let p = dir.path();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let link = format!("http://{}/run/7", listener.local_addr().unwrap());
    git.ok(p, &["switch", "-q", "-C", "linked", "main"]);
    std::fs::write(p.join("l.txt"), "l\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(
        p,
        &[
            "commit",
            "-q",
            "-m",
            "Linked",
            "-m",
            &format!("Agent-Logs-Url: {link}"),
        ],
    );
    git.ok(
        p,
        &["push", "-q", &w.s.url(&slath_tests::server::DEMO), "linked"],
    );
    let n = open(&w, &w.alice, "linked");
    let v = involvement(&w, &w.alice, n, None);
    assert_eq!(v["claimed"]["trailers"][0]["url"], json!(link));
    // Nor does rendering the page.
    let mut c = w.s.login("alice", slath_tests::server::PASSWORD);
    let page = c.get(&format!("/alice/demo/merge-requests/{n}"));
    assert_eq!(page.status, 200);
    std::thread::sleep(std::time::Duration::from_millis(500));
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("the server fetched the trailer's link: {other:?}"),
    }
}

fn disclose(w: &World, token: &str, n: i64, body: Value) -> slath_tests::http::Resp {
    w.api(
        token,
        "POST",
        &format!("/merge-requests/{n}/disclosure"),
        Some(body),
    )
}

/// The requirement `ai_disclosure` of `n`'s mergeability, if listed.
fn disclosure_row(w: &World, n: i64) -> Option<Value> {
    let r = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/{n}/mergeability"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == "ai_disclosure")
        .cloned()
}

fn set_required(w: &World, token: &str, value: &str) -> slath_tests::http::Resp {
    w.s.client().api(
        "PATCH",
        "/api/v1/repos/alice/demo",
        Some(token),
        Some(&json!({"ai_disclosure": value})),
    )
}

#[test]
fn conf_agent_20_required_disclosures_block_until_given() {
    let w = World::start();
    let (_, task, _git, _dir) = claimed_with(&w, json!({}));
    let own = open(&w, &w.alice, "topic");
    let order = open(&w, &task, "wo/1/fix");
    // Optional by default: nothing to give, nothing listed.
    assert_eq!(disclosure_row(&w, own), None);
    assert_eq!(
        involvement(&w, &w.alice, own, None)["disclosure_required"],
        false
    );
    // Only administrators set it; unknown values are refused.
    assert_eq!(set_required(&w, &w.bob, "everyone").status, 403);
    let r = set_required(&w, &w.alice, "always");
    assert_eq!(r.status, 422, "{}", r.body);
    let r = set_required(&w, &w.alice, "everyone");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["ai_disclosure"], "everyone");
    for n in [own, order] {
        let row = disclosure_row(&w, n).unwrap();
        assert_eq!(
            (&row["state"], &row["reason"]),
            (
                &json!("unmet"),
                &json!("AI involvement isn't disclosed; this repository asks for it.")
            )
        );
        assert_eq!(
            involvement(&w, &w.alice, n, None)["disclosure_required"],
            true
        );
    }
    // Readers can't give it; bad levels and tools are refused per field.
    let none = json!({"code": "none", "tests": "none", "docs": "none", "review": "none"});
    assert_eq!(disclose(&w, &w.carol, own, none.clone()).status, 403);
    let r = disclose(
        &w,
        &w.alice,
        own,
        json!({"code": "some", "tests": "none", "docs": "none", "review": "none"}),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("code"), "{}", r.body);
    let mut long = none.clone();
    long["tools"] = json!("x".repeat(201));
    assert_eq!(disclose(&w, &w.alice, own, long).status, 422);
    // "None" everywhere is a disclosure too, and meets the requirement.
    let r = disclose(&w, &w.alice, own, none.clone());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["author"], "alice");
    assert_eq!(r.json()["untrusted_content"], true);
    assert_eq!(disclosure_row(&w, own), None);
    let d = &involvement(&w, &w.carol, own, None)["claimed"]["disclosure"];
    assert_eq!(
        (&d["code"], &d["origin"]),
        (&json!("none"), &json!("writer"))
    );
    // The bot discloses its own work order's merge request with its task
    // token; giving it again replaces it.
    let generated = json!({"code": "generated", "tests": "assisted", "docs": "none",
                           "review": "none", "tools": "Claude Code"});
    let r = disclose(&w, &task, order, generated);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["origin"], "bot");
    // Not on another merge request, which it can see.
    assert_eq!(disclose(&w, &task, own, none.clone()).status, 403);
    let d = &involvement(&w, &w.alice, order, None)["claimed"]["disclosure"];
    assert_eq!(
        (&d["code"], &d["tools"], &d["author"]),
        (
            &json!("generated"),
            &json!("Claude Code"),
            &json!("claimer")
        )
    );
    assert_eq!(disclosure_row(&w, order), None);
    // `outside`: only outside contributors' merge requests need it.
    assert_eq!(set_required(&w, &w.alice, "outside").status, 200);
    let fresh = open(&w, &w.alice, "wo/1/other");
    assert_eq!(disclosure_row(&w, fresh), None);
    w.s.db.execute(&format!(
        "UPDATE merge_requests SET origin = 'outside_contributor' WHERE number = {fresh}"
    ));
    assert!(disclosure_row(&w, fresh).is_some());
}

/// The numbers of the open merge requests `query` lists, as `token`.
fn listed(w: &World, token: &str, query: &str) -> Vec<i64> {
    let r = w.api(token, "GET", &format!("/merge-requests?{query}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    let mut n: Vec<i64> = r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["number"].as_i64().unwrap())
        .collect();
    n.sort_unstable();
    n
}

#[test]
fn conf_agent_20_lists_filter_by_observed_and_claimed_apart() {
    let w = World::start();
    let (_, _task, git, dir) = claimed_with(&w, json!({}));
    let p = dir.path();
    let url = w.s.url(&slath_tests::server::DEMO);
    // A person's plain merge request, and one with a claiming trailer.
    let plain = open(&w, &w.alice, "topic");
    git.ok(p, &["switch", "-q", "-C", "claimed", "main"]);
    std::fs::write(p.join("c.txt"), "c\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(
        p,
        &[
            "commit",
            "-q",
            "-m",
            "Claimed",
            "-m",
            "Assisted-by: an editor plugin",
        ],
    );
    git.ok(p, &["push", "-q", &url, "claimed"]);
    let trailer = open(&w, &w.alice, "claimed");
    // A bot's.
    git.ok(p, &["switch", "-q", "-C", "agent-topic", "main"]);
    std::fs::write(p.join("a.txt"), "a\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Agent work"]);
    git.ok(p, &["push", "-q", &url_with(&w, &w.agent), "agent-topic"]);
    let bots = open(&w, &w.agent, "agent-topic");
    // Disclosures: "assisted" claims, "none" doesn't.
    let disclosed = open(&w, &w.alice, "wo/1/other");
    let level =
        |code: &str| json!({"code": code, "tests": "none", "docs": "none", "review": "none"});
    assert_eq!(
        disclose(&w, &w.alice, disclosed, level("assisted")).status,
        200
    );
    let denied = open(&w, &w.alice, "wo/1/fix");
    assert_eq!(disclose(&w, &w.alice, denied, level("none")).status, 200);

    let all = |q: &str| listed(&w, &w.alice, q);
    assert_eq!(all("observed=yes"), vec![bots]);
    assert_eq!(all("observed=no"), vec![plain, trailer, disclosed, denied]);
    assert_eq!(all("claimed=yes"), vec![trailer, disclosed]);
    assert_eq!(all("claimed=no"), vec![plain, bots, denied]);
    assert_eq!(all("observed=yes&claimed=yes"), Vec::<i64>::new());
    let r = w.api(&w.alice, "GET", "/merge-requests?observed=maybe", None);
    assert_eq!(r.status, 422, "{}", r.body);
    // The web list has them as views.
    let mut c = w.s.login("alice", slath_tests::server::PASSWORD);
    for (view, has, lacks) in [("ai-observed", bots, plain), ("ai-claimed", trailer, bots)] {
        let page = c
            .get(&format!("/alice/demo/merge-requests?view={view}"))
            .body;
        assert!(
            page.contains(&format!("/merge-requests/{has}\"")),
            "{view}: {page}"
        );
        assert!(
            !page.contains(&format!("/merge-requests/{lacks}\"")),
            "{view}: {page}"
        );
    }

    // A bound context record counts for those who see all records: here
    // writers, not readers.
    let record = json!({"schema": "slath-context/1", "agent": {"name": "coder"},
                        "summary": {"intent": "Explain"}, "binding": {"merge_request": plain}});
    let r = w.api(&w.agent, "POST", "/context-records", Some(record));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(all("observed=yes"), vec![plain, bots]);
    assert_eq!(listed(&w, &w.carol, "observed=yes"), vec![bots]);
    assert_eq!(
        involvement(&w, &w.carol, plain, None)["observed"]["context_records"],
        0
    );
    assert_eq!(
        involvement(&w, &w.alice, plain, None)["observed"]["context_records"],
        1
    );

    // A revision from before Slath counted its commits matches neither.
    w.s.db.execute(&format!(
        "UPDATE mr_revisions SET observed_commits = NULL, claimed_commits = NULL
         WHERE mr_id = (SELECT id FROM merge_requests WHERE number = {bots})"
    ));
    assert!(!all("observed=yes").contains(&bots));
    assert!(!all("observed=no").contains(&bots));
    assert!(!all("claimed=no").contains(&bots));
}

#[test]
fn conf_agent_20_the_merge_request_page_shows_involvement_apart() {
    use slath_tests::http::submit;
    let w = World::start();
    let (_, task, git, dir) = claimed_with(&w, json!({}));
    let p = dir.path();
    git.ok(p, &["switch", "-q", "wo/1/fix"]);
    std::fs::write(p.join("parser.rs"), "fn parse() {}\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(
        p,
        &["commit", "-q", "-m", "Parse", "-m", "Co-authored-by: Claude <noreply@anthropic.com>\nAgent-Logs-Url: https://agents.example/run/7"],
    );
    git.ok(p, &["push", "-q", &url_with(&w, &task), "wo/1/fix"]);
    let order = open(&w, &task, "wo/1/fix");
    let own = open(&w, &w.alice, "topic");
    let mut alice = w.s.login("alice", slath_tests::server::PASSWORD);
    let page = format!("/alice/demo/merge-requests/{order}");
    let body = alice.get(&page).body;
    assert!(body.contains("id=\"ai-involvement\""), "{body}");
    assert!(body.contains("Seen by Slath"), "{body}");
    assert!(
        body.contains("href=\"/alice/demo/work-orders/1\">work order 1</a>"),
        "{body}"
    );
    assert!(body.contains("(1 of 2 commits)"), "{body}");
    assert!(body.contains("Commit trailers"), "{body}");
    assert!(body.contains("Co-authored-by: <bdi>Claude</bdi>"), "{body}");
    assert!(
        body.contains("<a class=\"link-external\" href=\"https://agents.example/run/7\" rel=\"nofollow noopener noreferrer\">"),
        "{body}"
    );
    // A person's own merge request without anything: only the way to
    // disclose, for those who may. Readers see no section at all.
    let mine = alice.get(&format!("/alice/demo/merge-requests/{own}")).body;
    assert!(mine.contains("Disclose AI involvement"), "{mine}");
    assert!(!mine.contains("Seen by Slath"), "{mine}");
    let mut carol = w.s.login("carol", slath_tests::server::PASSWORD);
    let theirs = carol.get(&format!("/alice/demo/merge-requests/{own}")).body;
    assert!(!theirs.contains("id=\"ai-involvement\""), "{theirs}");
    assert_eq!(
        carol
            .get(&format!("/alice/demo/merge-requests/{own}/disclosure"))
            .status,
        403
    );

    // Required: the merge box says so and links the form.
    let settings = "/alice/demo/settings/general";
    let r = submit(
        &mut alice,
        settings,
        "/alice/demo/settings/merge-requests",
        &[("stalled_after_days", "14"), ("ai_disclosure", "everyone")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(alice.get(settings).body.contains(
        "id=\"aid-everyone\" type=\"radio\" name=\"ai_disclosure\" value=\"everyone\" checked"
    ));
    let mine = alice.get(&format!("/alice/demo/merge-requests/{own}")).body;
    assert!(
        mine.contains("Not disclosed yet; this repository asks for it before merging."),
        "{mine}"
    );
    assert!(mine.contains("AI involvement not disclosed"), "{mine}");
    // The form: a bad tools value keeps what was chosen.
    let form = format!("/alice/demo/merge-requests/{own}/disclosure");
    let long = "x".repeat(201);
    let r = submit(
        &mut alice,
        &form,
        &form,
        &[
            ("code", "assisted"),
            ("tests", "none"),
            ("docs", "none"),
            ("review", "none"),
            ("tools", &long),
        ],
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        r.body.contains(
            "id=\"code-assisted\" type=\"radio\" name=\"code\" value=\"assisted\" checked"
        ),
        "{}",
        r.body
    );
    let r = submit(
        &mut alice,
        &form,
        &form,
        &[
            ("code", "assisted"),
            ("tests", "none"),
            ("docs", "none"),
            ("review", "none"),
            ("tools", "an editor plugin"),
        ],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let mine = alice.get(&format!("/alice/demo/merge-requests/{own}")).body;
    assert!(
        mine.contains("<bdi>Code assisted · an editor plugin</bdi>"),
        "{mine}"
    );
    assert!(mine.contains("Change the disclosure"), "{mine}");
    assert!(!mine.contains("Not disclosed yet"), "{mine}");
    // Carol, a reader, sees the claim now.
    assert!(
        carol
            .get(&format!("/alice/demo/merge-requests/{own}"))
            .body
            .contains("Code assisted")
    );
}

#[test]
fn conf_agent_20_a_disclosure_without_a_level_names_the_field() {
    let w = World::start();
    let _claimed = claimed_with(&w, json!({}));
    let n = open(&w, &w.alice, "topic");
    let r = disclose(&w, &w.alice, n, json!({"code": "none"}));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("tests"), "{}", r.body);
    // Without the scope, it's refused before the body is looked at.
    let read = crate::work_orders::token(&w.s, "alice", &["repo:read"]);
    assert_eq!(disclose(&w, &read, n, json!({})).status, 403);
}

#[test]
fn conf_agent_26_agent_write_bodies_name_unknown_and_mistyped_members() {
    let w = World::start();
    let _claimed = claimed_with(&w, json!({}));
    let n = open(&w, &w.alice, "topic");
    let levels = json!({"code": "none", "tests": "none", "docs": "generated", "review": "none"});
    let with = |extra: Value| {
        let mut v = levels.clone();
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    // An agent writing `tool` for `tools` learns so, and nothing is kept.
    let r = disclose(&w, &w.alice, n, with(json!({"tool": "an editor plugin"})));
    assert_eq!(r.status, 422, "{}", r.body);
    let error = &r.json()["errors"][0];
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("unknown field `tool`"),
        "{error}"
    );
    let r = disclose(
        &w,
        &w.alice,
        n,
        with(json!({"tools": ["an editor plugin"]})),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["errors"][0]["field"], "tools", "{}", r.body);
    let involvement = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/{n}/involvement"),
        None,
    );
    assert_eq!(involvement.json()["claimed"]["disclosure"], Value::Null);
    // The correct body is taken.
    let r = disclose(&w, &w.alice, n, with(json!({"tools": "an editor plugin"})));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["tools"], "an editor plugin");
    // Opening and updating a merge request refuse unknown members too,
    // and an update that names one changes nothing.
    let r = w.api(
        &w.alice,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "topic", "titel": "Typo"})),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("unknown field `titel`"), "{}", r.body);
    let r = w.api(
        &w.alice,
        "PATCH",
        &format!("/merge-requests/{n}"),
        Some(json!({"title": "Renamed", "ready": true})),
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("unknown field `ready`"), "{}", r.body);
    let mr = w.api(&w.alice, "GET", &format!("/merge-requests/{n}"), None);
    assert_eq!(mr.json()["title"], "From topic");
}
