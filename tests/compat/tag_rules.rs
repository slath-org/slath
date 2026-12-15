// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tag rules (GIT-12): who may create matching tags and who may move or
//! delete them, by role or team, and immutable tags, for `git push` and
//! `jj git push` alike. Rejections name the rule.

use serde_json::{Value, json};
use slath_tests::http::create_token;
use slath_tests::server::{GitClient, PASSWORD};

use crate::jj::{Jj, jj_binaries};
use crate::owners::{APP, Org, org};

/// acme/app's URL with `user`'s token.
fn url_as(o: &Org, user: &str, token: &str) -> String {
    let url = o.s.url(&APP);
    let (scheme, rest) = url.split_once("://").unwrap();
    format!(
        "{scheme}://{user}:{token}@{}",
        rest.split_once('@').unwrap().1
    )
}

fn token(o: &Org, user: &str) -> String {
    create_token(&mut o.s.login(user, PASSWORD), user, &["repo:write"])
}

fn rule(o: &Org, body: Value) -> slath_tests::http::Resp {
    o.api(&o.alice, "POST", "/tag-rules", Some(body))
}

/// The rules of the tests: `v*` immutable, `web@*` created, moved, and
/// deleted only by admins and acme/leads (dave).
fn rules(o: &Org) {
    let r = rule(o, json!({"pattern": "v*", "change_role": "nobody"}));
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["create_role"], "write", "{v}");
    assert_eq!(v["immutable"], true, "{v}");
    let r = rule(
        o,
        json!({"pattern": "web@*", "create_role": "admin", "change_role": "admin", "teams": ["acme/leads"]}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["teams"], json!(["acme/leads"]));
}

/// Pushes `args` with Git in `w`; the `slath:` lines of its output and
/// whether it succeeded.
fn push(git: &GitClient, w: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = git.cmd(w).arg("push").args(args).output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn conf_git_12_tag_rules_are_managed_by_admins_only() {
    let o = org();
    let r = rule(&o, json!({"pattern": "v*", "create_role": "everyone"}));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("create_role"), "{}", r.body);
    let r = rule(&o, json!({"pattern": "v*", "change_role": "write"}));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(&o, json!({"pattern": "v*", "teams": ["acme/nobody"]}));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(&o, json!({"pattern": "refs:x"}));
    assert_eq!(r.status, 422, "{}", r.body);
    rules(&o);
    // Saving a pattern again replaces its rule.
    let r = rule(&o, json!({"pattern": "v*", "change_role": "admin"}));
    assert_eq!(r.status, 200, "{}", r.body);
    let list = o.api(&o.alice, "GET", "/tag-rules", None).json();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    // Sorted by pattern.
    assert_eq!(list[0]["pattern"], "v*");
    assert_eq!(list[0]["change_role"], "admin");
    assert_eq!(list[0]["immutable"], false);
    // Writers can't see or change them.
    let bob = token(&o, "bob");
    let r = o.api(&bob, "GET", "/tag-rules", None);
    assert_eq!(r.status, 403, "{}", r.body);
    let r = o.api(&bob, "POST", "/tag-rules", Some(json!({"pattern": "x"})));
    assert_eq!(r.status, 403, "{}", r.body);
    let id = list[1]["id"].as_str().unwrap();
    let r = o.api(&bob, "DELETE", &format!("/tag-rules/{id}"), None);
    assert_eq!(r.status, 403, "{}", r.body);
    let r = o.api(&o.alice, "DELETE", &format!("/tag-rules/{id}"), None);
    assert_eq!(r.status, 204, "{}", r.body);
    let r = o.api(&o.alice, "DELETE", &format!("/tag-rules/{id}"), None);
    assert_eq!(r.status, 404, "{}", r.body);
    let audit = o.s.db.query_one(
        "SELECT string_agg(action, ',' ORDER BY created_at) FROM audit_events WHERE action LIKE 'tag_rule.%'",
    );
    assert_eq!(
        audit,
        "tag_rule.set,tag_rule.set,tag_rule.set,tag_rule.delete"
    );
}

#[test]
fn conf_git_12_git_pushes_follow_tag_rules() {
    let o = org();
    rules(&o);
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let alice = o.s.url(&APP);
    let bob = url_as(&o, "bob", &token(&o, "bob"));
    let dave = url_as(&o, "dave", &token(&o, "dave"));
    git.ok(&w, &["init", "-q", "-b", "main"]);
    git.ok(&w, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git.ok(&w, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git.ok(&w, &["push", "-q", &alice, "main"]);
    git.ok(&w, &["tag", "v1.0", "HEAD~"]);
    git.ok(&w, &["tag", "web@1.0", "HEAD~"]);
    git.ok(&w, &["tag", "other", "HEAD~"]);

    // Writers create `v*` tags; nobody moves or deletes them.
    let (ok, err) = push(&git, &w, &[&bob, "v1.0"]);
    assert!(ok, "{err}");
    git.ok(&w, &["tag", "-f", "v1.0", "HEAD"]);
    for args in [
        vec![alice.as_str(), "-f", "v1.0"],
        vec![alice.as_str(), ":refs/tags/v1.0"],
    ] {
        let (ok, err) = push(&git, &w, &args);
        assert!(!ok, "an admin changed an immutable tag: {err}");
        assert!(
            err.contains("refs/tags/v1.0: the tag rule v* makes matching tags immutable: they can't be moved or deleted"),
            "{err}"
        );
    }

    // `web@*` only for admins and acme/leads.
    let (ok, err) = push(&git, &w, &[&bob, "web@1.0"]);
    assert!(!ok);
    assert!(
        err.contains(
            "the tag rule web@* lets only admins and members of acme/leads create matching tags"
        ),
        "{err}"
    );
    let (ok, err) = push(&git, &w, &[&dave, "web@1.0"]);
    assert!(ok, "{err}");
    git.ok(&w, &["tag", "-f", "web@1.0", "HEAD"]);
    let (ok, err) = push(&git, &w, &[&bob, "-f", "web@1.0"]);
    assert!(!ok);
    assert!(err.contains("move or delete matching tags"), "{err}");
    let (ok, err) = push(&git, &w, &[&dave, "-f", "web@1.0"]);
    assert!(ok, "{err}");
    let (ok, err) = push(&git, &w, &[&dave, ":refs/tags/web@1.0"]);
    assert!(ok, "{err}");

    // A push with a refused tag is refused as a whole.
    git.ok(&w, &["switch", "-q", "-c", "topic"]);
    git.ok(&w, &["tag", "web@2.0"]);
    let (ok, err) = push(&git, &w, &[&bob, "topic", "web@2.0"]);
    assert!(!ok, "{err}");
    let remote = git.ok(&w, &["ls-remote", &alice]);
    assert!(!remote.contains("refs/heads/topic"), "{remote}");

    // Tags no rule matches keep the defaults.
    let (ok, err) = push(&git, &w, &[&bob, "other"]);
    assert!(ok, "{err}");
    let (ok, err) = push(&git, &w, &[&bob, ":refs/tags/other"]);
    assert!(!ok);
    assert!(
        err.contains("moving or deleting a tag needs the maintain role"),
        "{err}"
    );
    let (ok, err) = push(&git, &w, &[&alice, ":refs/tags/other"]);
    assert!(ok, "{err}");

    // Without the rule, the tag is an ordinary one again.
    let list = o.api(&o.alice, "GET", "/tag-rules", None).json();
    let v = list
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pattern"] == "v*")
        .unwrap();
    let id = v["id"].as_str().unwrap();
    assert_eq!(
        o.api(&o.alice, "DELETE", &format!("/tag-rules/{id}"), None)
            .status,
        204
    );
    let (ok, err) = push(&git, &w, &[&alice, "-f", "v1.0"]);
    assert!(ok, "{err}");
}

#[test]
fn conf_git_12_jj_pushes_follow_tag_rules() {
    for (version, bin) in jj_binaries() {
        let o = org();
        rules(&o);
        let git = GitClient::new();
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("w");
        std::fs::create_dir_all(&w).unwrap();
        git.ok(&w, &["init", "-q", "-b", "main"]);
        git.ok(&w, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git.ok(&w, &["push", "-q", &o.s.url(&APP), "main"]);

        let bob = url_as(&o, "bob", &token(&o, "bob"));
        let jj = Jj::new(&version, &bin);
        let j = d.path().join("jj");
        jj.ok(d.path(), &["git", "clone", &bob, j.to_str().unwrap()]);
        jj.ok(&j, &["new", "main"]);
        jj.ok(&j, &["commit", "-m", "two"]);

        // `--tag`: writers create `v*` tags, can't move them.
        jj.ok(&j, &["tag", "set", "v1.0", "-r", "main"]);
        jj.ok(&j, &["git", "push", "--tag", "v1.0"]);
        jj.ok(&j, &["tag", "set", "v1.0", "-r", "@-", "--allow-move"]);
        let out = jj.run(&j, &["git", "push", "--tag", "v1.0"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {err}");
        assert!(
            err.contains("the tag rule v* makes matching tags immutable"),
            "{version}: {err}"
        );

        // `--all`: the refused tag refuses the whole push.
        // `@` needs quoting in jj's names.
        jj.ok(&j, &["tag", "set", "\"web@1.0\"", "-r", "@-"]);
        let out = jj.run(&j, &["git", "push", "--all"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {err}");
        assert!(
            err.contains("the tag rule web@* lets only admins and members of acme/leads create"),
            "{version}: {err}"
        );
        let remote = git.ok(&w, &["ls-remote", "--tags", &o.s.url(&APP)]);
        assert!(!remote.contains("web@1.0"), "{version}: {remote}");
        assert!(remote.contains("refs/tags/v1.0"), "{version}: {remote}");
    }
}

#[test]
fn conf_git_12_tag_lists_filter_by_prefix_and_project() {
    let o = org();
    let git = GitClient::new();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    crate::projects::seed(&o, &git, &w);
    for t in [
        "web@1.0",
        "web@2.0",
        "web-v3",
        "apps/web/v1.0",
        "webapp@1.0",
        "engine-v1",
        "v1.0",
    ] {
        git.ok(&w, &["tag", t]);
    }
    git.ok(&w, &["push", "-q", "--tags", &o.s.url(&APP)]);
    let names = |q: &str| -> Vec<String> {
        let r = o.api(&o.alice, "GET", &format!("/tags{q}"), None);
        assert_eq!(r.status, 200, "{q}: {}", r.body);
        let mut v: Vec<String> = r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(names("").len(), 7);
    assert_eq!(
        names("?project=web"),
        ["apps/web/v1.0", "web-v3", "web@1.0", "web@2.0"]
    );
    assert_eq!(names("?prefix=web@"), ["web@1.0", "web@2.0"]);
    assert_eq!(names("?project=web&prefix=web@2"), ["web@2.0"]);
    assert_eq!(names("?project=engine"), ["engine-v1"]);
    let r = o.api(&o.alice, "GET", "/tags?project=nope", None);
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("project"), "{}", r.body);

    // The page filters the same way, with a Project field.
    let mut c = o.s.login("alice", PASSWORD);
    let page = c.get("/acme/app/tags?project=web&prefix=web%40").body;
    assert!(page.contains("id=\"tag-project\""), "{page}");
    assert!(page.contains(">web@2.0</bdi>"), "{page}");
    assert!(!page.contains(">web-v3</bdi>"), "{page}");
    assert!(!page.contains(">v1.0</bdi>"), "{page}");
    let page = c.get("/acme/app/tags?project=nope").body;
    assert!(
        page.contains("nope isn&#39;t a project of this repository."),
        "{page}"
    );
    let page = c.get("/acme/app/tags?prefix=zzz").body;
    assert!(page.contains("No tags match."), "{page}");
}
