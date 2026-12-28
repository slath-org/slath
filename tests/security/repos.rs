// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository lifecycle and visibility.

use slath_tests::http::{Client, Resp, create_repo, submit};
use slath_tests::server::TestServer;

pub const PW: &str = "correct horse battery staple";

/// Status and body with per-response values (nonces, tokens, IDs) blanked.
pub fn normalized(r: &Resp) -> (u16, String) {
    let mut out = String::new();
    let mut rest = r.body.as_str();
    while let Some(i) = rest.find(['"', '>']) {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let end = rest.find(['"', '<']).unwrap_or(rest.len());
        let value = &rest[..end];
        let random = value.len() >= 20
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b));
        out.push_str(if random { "*" } else { value });
        rest = &rest[end..];
    }
    out.push_str(rest);
    (r.status, out)
}

fn setup() -> (TestServer, Client) {
    let s = TestServer::start_with(&[]);
    s.create_user("alice", PW, false);
    s.create_user("bob", PW, false);
    let a = s.login("alice", PW);
    (s, a)
}

#[test]
fn conf_git_03_private_repos_are_indistinguishable_from_missing_ones() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "secret", "private");
    create_repo(&mut a, "alice", "open", "public");
    let mut bob = s.login("bob", PW);
    let mut anon = s.client();
    for c in [&mut bob, &mut anon] {
        for suffix in [
            "",
            "/settings/general",
            "/settings/access",
            "/settings/danger",
        ] {
            let private = c.get(&format!("/alice/secret{suffix}"));
            let missing = c.get(&format!("/alice/nothere{suffix}"));
            assert_eq!(private.status, 404, "{suffix}");
            // The pages echo the requested URL (sign-in link); nothing else differs.
            let (p, m) = (normalized(&private), normalized(&missing));
            assert_eq!(
                (p.0, p.1.replace("secret", "X")),
                (m.0, m.1.replace("nothere", "X")),
                "{suffix}"
            );
            assert_eq!(private.header("location"), None);
        }
        assert_eq!(c.get("/alice/open").status, 200);
    }
    assert_eq!(a.get("/alice/secret").status, 200);
    // Profile lists show only what the viewer may see.
    assert!(!anon.get("/alice").body.contains("secret"));
    assert!(anon.get("/alice").body.contains("alice/open"));
    assert!(a.get("/alice").body.contains("alice/secret"));
    assert!(!anon.get("/").body.contains("secret"));
}

#[test]
fn conf_git_03_explore_lists_what_the_viewer_may_read_by_their_own_access() {
    let (s, mut a) = setup();
    s.create_user("boss", PW, true);
    create_repo(&mut a, "alice", "secret", "private");
    create_repo(&mut a, "alice", "inside", "internal");
    create_repo(&mut a, "alice", "open", "public");
    let lists = |c: &mut Client| {
        let body = c.get("/-/explore").body;
        ["alice/secret", "alice/inside", "alice/open"].map(|r| body.contains(r))
    };
    // Anonymous visitors: public only.
    assert_eq!(lists(&mut s.client()), [false, false, true]);
    // Another person: internal ones too.
    assert_eq!(lists(&mut s.login("bob", PW)), [false, true, true]);
    // The owner: their private one as well.
    assert_eq!(lists(&mut a), [true, true, true]);
    // A site administrator without a role sees what their own access gives,
    // not every private repository; the page still opens for them.
    let mut boss = s.login("boss", PW);
    assert_eq!(lists(&mut boss), [false, true, true]);
    assert_eq!(boss.get("/alice/secret").status, 200);
}

#[test]
fn conf_git_04_new_repository_is_initialized_on_disk() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "proj", "private");
    let id =
        s.db.query_one("SELECT id::text FROM repositories WHERE name = 'proj'");
    let path = s
        .data_dir()
        .join("repos")
        .join(&id[..2])
        .join(format!("{id}.git"));
    assert!(path.join("HEAD").is_file());
    let cfg = std::fs::read_to_string(path.join("config")).unwrap();
    assert!(cfg.contains("fsckObjects = true"), "{cfg}");
    assert!(
        std::fs::read_dir(s.data_dir().join("repos").join(".tmp"))
            .unwrap()
            .next()
            .is_none(),
        "no leftovers"
    );
    let home = a.get("/alice/proj");
    assert!(home.body.contains("This repository is empty"));
    assert!(home.body.contains(&format!("{}/alice/proj.git", s.base())));
    // Before the first push, the history is empty rather than missing.
    let commits = a.get("/alice/proj/commits");
    assert_eq!(commits.status, 200, "{}", commits.body);
    assert!(commits.body.contains("No commits yet."), "{}", commits.body);
    // A branch other than the default one exists: still no 404.
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(&path)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.org")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.org")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let tree = git(&["hash-object", "-t", "tree", "-w", "--stdin"]);
    let commit = git(&["commit-tree", &tree, "-m", "first"]);
    git(&["update-ref", "refs/heads/other", &commit]);
    let commits = a.get("/alice/proj/commits");
    assert_eq!(commits.status, 200, "{}", commits.body);
    assert!(
        commits.body.contains("has no commits yet"),
        "{}",
        commits.body
    );
    assert_eq!(a.get("/alice/proj/commits/other").status, 200);
    assert_eq!(a.get("/alice/proj/commits/nothere").status, 404);
    // Duplicate names fail case-insensitively.
    let r = submit(
        &mut a,
        "/-/new",
        "/-/new",
        &[
            ("namespace", "alice"),
            ("name", "PROJ"),
            ("visibility", "private"),
        ],
    );
    assert_eq!(r.status, 422);
    // Nobody creates repositories in someone else's namespace.
    let mut bob = s.login("bob", PW);
    let r = submit(
        &mut bob,
        "/-/new",
        "/-/new",
        &[
            ("namespace", "alice"),
            ("name", "intruder"),
            ("visibility", "public"),
        ],
    );
    assert_eq!(r.status, 422);
    assert!(r.body.contains("You can"), "{}", r.body);
}

#[test]
fn conf_rbac_01_rename_redirects_only_readers() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "secret", "private");
    create_repo(&mut a, "alice", "open", "public");
    for (old, new) in [("secret", "hidden"), ("open", "shown")] {
        let r = submit(
            &mut a,
            &format!("/alice/{old}/settings/general"),
            &format!("/alice/{old}/settings/rename"),
            &[("name", new)],
        );
        assert_eq!(r.status, 303, "{}", r.body);
    }
    // The owner follows the redirect, keeping the rest of the path.
    let r = a.get("/alice/secret/settings/general?x=1");
    assert_eq!(r.status, 301);
    assert_eq!(
        r.header("location"),
        Some("/alice/hidden/settings/general?x=1")
    );
    // Others learn nothing about the private repository's new name.
    let mut bob = s.login("bob", PW);
    for c in [&mut bob, &mut s.client()] {
        let r = c.get("/alice/secret");
        assert_eq!(r.status, 404);
        assert_eq!(r.header("location"), None);
        assert!(!r.body.contains("alice/hidden"));
        // Public repositories redirect everyone.
        let r = c.get("/alice/open");
        assert_eq!(r.status, 301);
        assert_eq!(r.header("location"), Some("/alice/shown"));
    }
    // Creating a repository with the old name takes it over.
    create_repo(&mut a, "alice", "open", "private");
    assert_eq!(a.get("/alice/open").status, 200);
}

#[test]
fn conf_git_03_deleted_repository_is_invisible_immediately() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "doomed", "public");
    let id =
        s.db.query_one("SELECT id::text FROM repositories WHERE name = 'doomed'");
    // A wrong confirmation does nothing.
    let r = submit(
        &mut a,
        "/alice/doomed/settings/danger",
        "/alice/doomed/settings/danger",
        &[("confirm", "doomed")],
    );
    assert_eq!(r.status, 422);
    let r = submit(
        &mut a,
        "/alice/doomed/settings/danger",
        "/alice/doomed/settings/danger",
        &[("confirm", "alice/doomed")],
    );
    assert_eq!(r.status, 303);
    assert_eq!(a.get("/alice/doomed").status, 404);
    assert_eq!(s.client().get("/alice/doomed").status, 404);
    assert!(!s.client().get("/").body.contains("doomed"));
    // A job moves the data to the trash.
    let trash = s.data_dir().join("trash").join(format!("{id}.git"));
    for _ in 0..100 {
        if trash.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(trash.join("HEAD").is_file(), "moved to the trash");
}

/// The name of a deleted repository is free at once. What gets it has nothing
/// of the old one, which comes back as long as nobody else has the name.
#[test]
fn the_name_of_a_deleted_repository_is_free() {
    let (s, mut a) = setup();
    s.create_user("ada", PW, true);
    let mut ada = s.login("ada", PW);
    let delete = |a: &mut Client| {
        let page = "/alice/again/settings/danger";
        let r = submit(a, page, page, &[("confirm", "alice/again")]);
        assert_eq!(r.status, 303);
        assert_eq!(a.get("/alice/again").status, 404);
    };
    let mut ids = Vec::new();
    for _ in 0..3 {
        create_repo(&mut a, "alice", "again", "private");
        assert_eq!(a.get("/alice/again/issues/1").status, 404);
        let issue = [("title", "From the one before")];
        let r = submit(
            &mut a,
            "/alice/again/issues/new",
            "/alice/again/issues",
            &issue,
        );
        assert_eq!(r.status, 303, "{}", r.body);
        ids.push(s.db.query_one(
            "SELECT id::text FROM repositories WHERE name = 'again' AND state = 'active'",
        ));
        if ids.len() < 3 {
            delete(&mut a);
        }
    }
    let has_name = || {
        s.db.query_one("SELECT string_agg(id::text, ' ') FROM repositories WHERE name = 'again' AND state = 'active'")
    };
    let mut restore = |id: &str| {
        let path = format!("/-/admin/repos/{id}/restore");
        submit(&mut ada, "/-/admin/repos", &path, &[])
    };
    let r = restore(&ids[0]);
    assert_eq!(r.status, 409);
    assert!(
        r.body.contains("Another repository has this name now."),
        "{}",
        r.body
    );
    assert_eq!(has_name(), ids[2]);

    // Its data is still where it was, and it comes back once the name is free.
    delete(&mut a);
    assert_eq!(restore(&ids[0]).status, 303);
    assert_eq!(has_name(), ids[0]);
    assert_eq!(a.get("/alice/again/issues/1").status, 200);
    assert_eq!(restore(&ids[1]).status, 409);
}

#[test]
fn conf_rbac_01_collaborators_gain_and_lose_access() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "team", "private");
    let mut bob = s.login("bob", PW);
    assert_eq!(bob.get("/alice/team").status, 404);
    let r = submit(
        &mut a,
        "/alice/team/settings/access",
        "/alice/team/settings/access",
        &[("username", "bob"), ("role", "write")],
    );
    assert_eq!(r.status, 303);
    assert_eq!(bob.get("/alice/team").status, 200);
    // A writer isn't an administrator: settings stay hidden.
    assert_eq!(bob.get("/alice/team/settings/general").status, 404);
    let token = slath_tests::http::csrf_token(&bob.get("/alice/team").body).unwrap();
    let r = bob.post_form(
        "/alice/team/settings/rename",
        &[("_csrf", &token), ("name", "stolen")],
    );
    assert_eq!(r.status, 404);
    let r = submit(
        &mut a,
        "/alice/team/settings/access",
        "/alice/team/settings/access/bob/remove",
        &[],
    );
    assert_eq!(r.status, 303);
    assert_eq!(bob.get("/alice/team").status, 404);
}

#[test]
fn conf_auth_03_visibility_change_needs_sudo() {
    let (s, mut a) = setup();
    create_repo(&mut a, "alice", "proj", "private");
    s.db.execute("UPDATE sessions SET sudo_until = NULL");
    let r = submit(
        &mut a,
        "/alice/proj/settings/general",
        "/alice/proj/settings/visibility",
        &[("visibility", "public")],
    );
    assert_eq!(r.status, 303);
    assert!(r.header("location").unwrap().starts_with("/-/sudo"));
    assert_eq!(s.client().get("/alice/proj").status, 404, "still private");
    let r = submit(
        &mut a,
        "/alice/proj/settings/danger",
        "/alice/proj/settings/danger",
        &[("confirm", "alice/proj")],
    );
    assert!(r.header("location").unwrap().starts_with("/-/sudo"));
    assert_eq!(a.get("/alice/proj").status, 200, "not deleted");
}

#[test]
fn archived_repositories_show_a_notice() {
    let (_s, mut a) = setup();
    create_repo(&mut a, "alice", "old", "public");
    let r = submit(
        &mut a,
        "/alice/old/settings/general",
        "/alice/old/settings/state/archive",
        &[],
    );
    assert_eq!(r.status, 303);
    assert!(
        a.get("/alice/old")
            .body
            .contains("This repository is archived.")
    );
    let r = submit(
        &mut a,
        "/alice/old/settings/general",
        "/alice/old/settings/state/unarchive",
        &[],
    );
    assert_eq!(r.status, 303);
    assert!(
        !a.get("/alice/old")
            .body
            .contains("This repository is archived.")
    );
}

#[test]
fn the_description_shows_on_every_repository_page() {
    let (_s, mut a) = setup();
    create_repo(&mut a, "alice", "proj", "public");
    let shown = r#"<p class="repo-description text-secondary">Tools &#38; more</p>"#;
    assert!(!a.get("/alice/proj").body.contains("repo-description"));
    let r = submit(
        &mut a,
        "/alice/proj/settings/general",
        "/alice/proj/settings/general",
        &[("description", "Tools & more"), ("default_branch", "main")],
    );
    assert_eq!(r.status, 303);
    for page in ["", "/issues", "/commits", "/branches", "/settings/general"] {
        let body = a.get(&format!("/alice/proj{page}")).body;
        assert_eq!(body.matches(shown).count(), 1, "{page}");
    }
}

#[test]
fn org_members_create_repositories_in_their_org() {
    let (s, mut a) = setup();
    submit(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    submit(
        &mut a,
        "/acme/-/members",
        "/acme/-/members",
        &[("username", "bob"), ("role", "member")],
    );
    let mut bob = s.login("bob", PW);
    create_repo(&mut bob, "acme", "tool", "private");
    // Bob is a plain member (no default access), but created it; the org
    // owner administers it.
    assert_eq!(a.get("/acme/tool/settings/general").status, 200);
}

#[test]
fn conf_rbac_01_internal_repositories_need_a_sign_in() {
    use slath_tests::http::{create_repo, create_token, submit};
    let s = slath_tests::server::TestServer::start_with(&[]);
    s.create_user("alice", slath_tests::server::PASSWORD, false);
    s.create_user("bob", slath_tests::server::PASSWORD, false);
    let mut a = s.login("alice", slath_tests::server::PASSWORD);
    create_repo(&mut a, "alice", "team", "internal");
    let r = submit(
        &mut a,
        "/alice/team/issues/new",
        "/alice/team/issues",
        &[("title", "Internal walrus"), ("body", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(a.get("/alice/team").body.contains("Internal</span>"));

    // Any signed-in user reads it, opens issues, but can't change it.
    let mut bob = s.login("bob", slath_tests::server::PASSWORD);
    assert_eq!(bob.get("/alice/team").status, 200);
    assert_eq!(bob.get("/alice/team/issues/1").status, 200);
    assert!(
        bob.get("/alice").body.contains("alice/team") || bob.get("/alice").body.contains("team")
    );
    assert!(
        bob.get("/-/search?q=walrus")
            .body
            .contains("Internal walrus")
    );
    assert_eq!(bob.get("/alice/team/settings/general").status, 404);
    let r = submit(
        &mut bob,
        "/alice/team/issues/new",
        "/alice/team/issues",
        &[("title", "From bob"), ("body", "")],
    );
    assert_eq!(r.status, 303, "{}", r.body);
    let token = create_token(&mut bob, "t", &["repo:read"]);
    let r = bob.api("GET", "/api/v1/repos/alice/team", Some(&token), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["visibility"], "internal");

    // Signed-out visitors and tokens without access see nothing.
    let mut anon = s.client();
    for path in ["/alice/team", "/alice/team/issues/1", "/alice/team/commits"] {
        assert_eq!(anon.get(path).status, 404, "{path}");
    }
    assert!(!anon.get("/alice").body.contains("alice/team"));
    let found = anon.get("/-/search?q=walrus").body;
    assert!(!found.contains("Internal walrus"), "{found}");
    assert!(found.contains("No results for"), "{found}");
    assert_eq!(
        anon.api("GET", "/api/v1/repos/alice/team", None, None)
            .status,
        404
    );
    let r = anon.get("/alice/team.git/info/refs?service=git-upload-pack");
    assert!(r.status == 401 || r.status == 404, "{}", r.status);

    // The visibility can be changed in the settings and the API.
    let write = create_token(&mut a, "w", &["repo:write"]);
    let r = a.api(
        "PATCH",
        "/api/v1/repos/alice/team",
        Some(&write),
        Some(&serde_json::json!({"visibility": "secret"})),
    );
    assert_eq!(r.status, 422);
}
