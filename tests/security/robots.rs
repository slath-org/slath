// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What `/robots.txt` lets crawlers read, as they read it themselves.

use slath_http::routes::route_table;
use slath_tests::server::{DEMO, TestServer};

use crate::routes::concrete;

/// The pages that crawlers may read. All others are left out, so that a new
/// page is either here or has a rule.
const OPEN: &[&str] = &[
    "/",
    "/-/assets/{hash}/{*file}",
    "/-/avatars/{file}",
    "/-/explore",
    "/-/logos/{file}",
    "/robots.txt",
    "/{ns}",
    "/{ns}/{repo}",
    "/{ns}/{repo}/blob/{*rest}",
    "/{ns}/{repo}/forks",
    "/{ns}/{repo}/issues",
    "/{ns}/{repo}/issues/{n}",
    "/{ns}/{repo}/labels",
    "/{ns}/{repo}/merge-requests",
    "/{ns}/{repo}/merge-requests/{n}",
    "/{ns}/{repo}/milestones",
    "/{ns}/{repo}/projects",
    "/{ns}/{repo}/projects/{name}",
    "/{ns}/{repo}/raw/{*rest}",
    "/{ns}/{repo}/releases",
    "/{ns}/{repo}/releases/feed.json",
    "/{ns}/{repo}/releases/latest",
    "/{ns}/{repo}/releases/tag/{*rest}",
    "/{ns}/{repo}/tags",
    "/{ns}/{repo}/tree/{*rest}",
    "/{ns}/{repo}/{n}",
];

/// Whether a path begins with a pattern of RFC 9309: `*` is any text, and
/// `$` at the end of it the end of the path.
fn matches(pattern: &str, path: &str) -> bool {
    let (pattern, to_the_end) = match pattern.strip_suffix('$') {
        Some(pattern) => (pattern, true),
        None => (pattern, false),
    };
    let mut parts = pattern.split('*');
    let Some(mut rest) = parts.next().and_then(|first| path.strip_prefix(first)) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return !to_the_end || rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if to_the_end && parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    true
}

/// The longest rule counts, and of two as long the one that allows.
fn allows(robots: &str, path: &str) -> bool {
    let rules = robots.lines().filter_map(|line| {
        let (kind, pattern) = line.split_once(": ")?;
        let is_allowed = match kind {
            "Allow" => true,
            "Disallow" => false,
            _ => return None,
        };
        matches(pattern, path).then_some((pattern.len(), is_allowed))
    });
    rules.max().is_none_or(|(_, is_allowed)| is_allowed)
}

#[test]
fn patterns_match_as_crawlers_read_them() {
    for (pattern, path, expected) in [
        ("/", "/a", true),
        ("/a", "/ab", true),
        ("/a$", "/ab", false),
        ("/*/b/", "/a/b/c", true),
        ("/*/b/", "/a/b", false),
        ("/*/x*.diff$", "/a/x/1.diff", true),
        ("/*/x*.diff$", "/a/x/1.diff.txt", false),
        ("/*?", "/a?b", true),
        ("/*?", "/a", false),
    ] {
        assert_eq!(matches(pattern, path), expected, "{pattern} {path}");
    }
}

#[test]
fn crawlers_read_what_people_look_for_and_nothing_endless() {
    let s = TestServer::start();
    let robots = || {
        let r = s.client().get("/robots.txt");
        assert_eq!(r.status, 200, "{}", r.body);
        let kind = r.header("content-type");
        assert_eq!(kind, Some("text/plain; charset=utf-8"));
        r.body
    };
    // Nothing here is for everybody.
    let text = robots();
    assert_eq!(text, "User-agent: *\nDisallow: /\n");
    s.db.execute("UPDATE repositories SET visibility = 'public'");
    let text = robots();

    let mut undecided = Vec::new();
    let table = route_table();
    for open in OPEN {
        assert!(table.iter().any(|(path, _)| path == open), "no page {open}");
    }
    for (template, _) in table {
        // On a port of its own.
        if template == "/metrics" {
            continue;
        }
        let path = concrete(template, false, "0123abcd");
        let is_open = OPEN.contains(&template);
        // Crawlers don't send forms.
        if allows(&text, &path) != is_open && s.client().get(&path).status != 405 {
            undecided.push(template);
        }
    }
    assert!(undecided.is_empty(), "allow or refuse them: {undecided:#?}");

    for path in [
        "/alice/demo/issues?state=all",
        "/alice/demo/issues?state=all&page=2",
        "/alice/demo/merge-requests?state=all&page=2",
        "/alice/demo/releases?page=2",
        "/alice/demo/tree/main",
        "/alice/demo/tree/main/blame/x",
    ] {
        assert!(allows(&text, path), "{path}");
    }
    for path in [
        "/alice/demo.git/info/refs?service=git-upload-pack",
        "/alice/demo/blob/topic/README.md",
        "/alice/demo/blob/v1.0/README.md",
        "/alice/demo/commits/main?page=2",
        "/alice/demo/issues?state=all&label=bug",
        "/alice/demo/issues?q=x",
        "/alice/demo/merge-requests/1.diff",
        "/alice/demo/merge-requests/1.patch",
        "/alice/demo/merge-requests/1/files",
        "/alice/demo/raw/0123abcd/x.bin",
        "/alice/demo/tree/mainly",
        "/api/v1/repos/alice/demo/issues?page=2",
        "/api/v1/repos/alice/demo/tree/main",
    ] {
        assert!(!allows(&text, path), "{path}");
    }

    // A name that's a rule of its own wouldn't be one.
    s.db.execute("UPDATE repositories SET default_branch = 'v1/x$'");
    let text = robots();
    assert!(allows(&text, "/alice/demo/blob/v1/x%24/README.md"));
    assert!(!allows(&text, "/alice/demo/blob/v1/README.md"));
    assert!(!allows(&text, "/alice/demo/blob/main/README.md"));
}

#[test]
fn administrators_can_have_rules_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("robots.txt");
    std::fs::write(&file, "User-agent: *\nDisallow: /private\n").unwrap();
    let path = file.to_str().unwrap();
    let s = TestServer::start_opts(&[DEMO], "", &[("SLATH__SERVER__ROBOTS_FILE", path)]);
    let r = s.client().get("/robots.txt");
    assert_eq!(r.body, "User-agent: *\nDisallow: /private\n");
    // Without a restart. Crawlers stay away from a server that fails here.
    std::fs::write(&file, "User-agent: *\nAllow: /\n").unwrap();
    let r = s.client().get("/robots.txt");
    assert_eq!(r.body, "User-agent: *\nAllow: /\n");
    std::fs::remove_file(&file).unwrap();
    let r = s.client().get("/robots.txt");
    assert_eq!(r.status, 500);
    assert!(!r.body.contains(path), "{}", r.body);
}
