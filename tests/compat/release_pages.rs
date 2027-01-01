// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Releases from the pages: preparing, publishing, and withdrawing them.

use slath_tests::http::{Client, Part, Resp, csrf_token, multipart, submit};
use slath_tests::server::PASSWORD;

use crate::releases::Releases;

const LIST: &str = "/alice/demo/releases";
const V1: &str = "/alice/demo/releases/tag/v1";

/// The value after `before` in a page.
fn after<'a>(page: &'a str, before: &str) -> &'a str {
    let rest = page.split_once(before);
    let (_, rest) = rest.unwrap_or_else(|| panic!("no {before} in {page}"));
    rest.split('"').next().unwrap()
}

/// Where the forms of the release of `v1` go, without the last part.
fn address(c: &mut Client) -> String {
    let page = c.get(V1).body;
    format!(
        "{LIST}/{}",
        &after(&page, &format!("action=\"{LIST}/"))[..36]
    )
}

/// Sends the form with these files.
fn upload(c: &mut Client, files: &[(&str, &[u8])]) -> Resp {
    let to = format!("{}/files", address(c));
    let token = csrf_token(&c.get(V1).body).unwrap();
    let mut parts: Vec<Part<'_>> = vec![("_csrf", None, token.as_bytes())];
    parts.extend(
        files
            .iter()
            .map(|(name, data)| ("files", Some(*name), *data)),
    );
    let (kind, body) = multipart(&parts);
    c.request("POST", &to, &[], Some((&kind, body)))
}

fn leads_to(r: &Resp, path: &str) {
    let to = r.header("location").unwrap_or_default();
    assert_eq!((r.status, to), (303, path), "{}", r.body);
}

#[test]
fn conf_release_01_people_release_from_the_pages() {
    let r = Releases::start();
    let sign_in = |name: &str| r.w.s.login(name, PASSWORD);
    let (mut alice, mut bob, mut carol) = (sign_in("alice"), sign_in("bob"), sign_in("carol"));
    let new = format!("{LIST}/new");
    let nothing = carol.get(LIST).body;
    assert!(nothing.contains("Nothing has been released yet."));
    assert!(!nothing.contains(&new));
    assert_eq!(carol.get(&new).status, 403);
    assert_eq!(r.w.s.client().get(LIST).status, 404);

    // A tag that isn't there is refused, and what was entered stays.
    let form = |tag| [("tag", tag), ("notes", "It **works**."), ("title", "")];
    let was = submit(&mut bob, &new, LIST, &form("v9"));
    assert_eq!(was.status, 422, "{}", was.body);
    assert!(was.body.contains("Push it first.") && was.body.contains("It **works**."));
    leads_to(&submit(&mut bob, &new, LIST, &form("v1")), V1);

    // Those who only read don't see the draft anywhere.
    for page in [LIST, "/alice/demo/tags", "/alice/demo"] {
        let seen = carol.get(page).body;
        assert!(!seen.contains("releases/tag/v1"), "{page}: {seen}");
    }
    assert_eq!(carol.get(V1).status, 404);
    assert!(bob.get(LIST).body.contains(V1));
    assert!(bob.get("/alice/demo/tags").body.contains("Draft release"));

    // Files are added one after the other; one with a problem stops it.
    let files: [(&str, &[u8]); 2] = [("a tool.tar", b"a tool"), (".hidden", b"x")];
    let was = upload(&mut bob, &files);
    assert_eq!(was.status, 422, "{}", was.body);
    assert!(
        was.body
            .contains(".hidden: Its name can&#39;t begin with a dot.")
    );
    assert!(was.body.contains("files/a%20tool.tar"));
    let big = vec![7_u8; 2048];
    let was = upload(&mut bob, &[("big.bin", &big)]);
    assert!(
        was.body
            .contains("big.bin: A file of a release can have at most")
    );
    let was = upload(&mut bob, &[("empty.txt", b"")]);
    assert!(was.body.contains("empty.txt: The file is empty."));
    assert!(
        upload(&mut bob, &[("", b"")])
            .body
            .contains("Choose a file.")
    );
    let at = address(&mut bob);
    let file = format!("{at}/files/a%20tool.tar");
    assert_eq!(bob.get(&file).body, "a tool");
    assert_eq!(carol.get(&file).status, 404);

    // It publishes what the page has shown, and nothing else.
    let version = after(&bob.get(V1).body, "name=\"version\" value=\"").to_owned();
    leads_to(&upload(&mut bob, &[("more.tar", b"more")]), V1);
    let publish = format!("{at}/publish");
    let was = submit(&mut bob, V1, &publish, &[("version", &version)]);
    assert_eq!(was.status, 422, "{}", was.body);
    assert!(was.body.contains("The draft has changed since you looked."));
    let remove = format!("{at}/files/remove");
    for _ in 0..2 {
        leads_to(&submit(&mut bob, V1, &remove, &[("name", "more.tar")]), V1);
    }
    let version = after(&bob.get(V1).body, "name=\"version\" value=\"").to_owned();
    leads_to(
        &submit(&mut bob, V1, &publish, &[("version", &version)]),
        V1,
    );

    // Now everybody who reads the repository finds it.
    for page in [LIST, "/alice/demo/tags", "/alice/demo"] {
        assert!(carol.get(page).body.contains(V1), "{page}");
    }
    let page = carol.get(V1).body;
    assert!(page.contains("It <strong>works</strong>."));
    assert!(page.contains("a tool.tar\nEND") && !page.contains("/edit\""));
    leads_to(&carol.get(&format!("{LIST}/latest")), V1);
    let latest = carol.get(&format!("{LIST}/latest/download/a%20tool.tar"));
    let download = format!("{LIST}/download/v1/a%20tool.tar");
    leads_to(&latest, &download);
    assert_eq!(carol.get(&download).body, "a tool");

    // Notes can be corrected, by those who write.
    let edit = format!("{at}/edit");
    assert_eq!(carol.get(&edit).status, 403);
    let texts = [("title", "The first"), ("notes", "It works, mostly.")];
    leads_to(&submit(&mut bob, &edit, &edit, &texts), V1);
    let page = carol.get(V1).body;
    assert!(page.contains("The first") && page.contains("notes corrected"));

    // Withdrawing takes more, and a reason.
    let withdraw = format!("{at}/withdraw");
    assert!(!bob.get(&edit).body.contains(&withdraw));
    let was = submit(&mut bob, &edit, &withdraw, &[("reason", "Wrong")]);
    assert_eq!(was.status, 403);
    let was = submit(&mut alice, &edit, &withdraw, &[("reason", "")]);
    assert_eq!(was.status, 422);
    assert!(was.body.contains("Say why, for those who use it."));
    let why = [("reason", "It deletes too much.")];
    leads_to(&submit(&mut alice, &edit, &withdraw, &why), V1);
    let page = carol.get(V1).body;
    assert!(page.contains("Withdrawn: It deletes too much.") && page.contains("a tool.tar"));
    assert!(!page.contains(&download));
    assert_eq!(carol.get(&download).status, 410);
    assert_eq!(carol.get(&format!("{LIST}/latest")).status, 404);
    assert!(!carol.get("/alice/demo").body.contains("Latest release"));
}

#[test]
fn conf_release_01_the_page_says_when_a_tag_has_moved() {
    let r = Releases::start();
    let mut bob = r.w.s.login("bob", PASSWORD);
    let new = format!("{LIST}/new");
    leads_to(&submit(&mut bob, &new, LIST, &[("tag", "v1")]), V1);
    let publish = format!("{}/publish", address(&mut bob));
    let version = after(&bob.get(V1).body, "name=\"version\" value=\"").to_owned();
    r.git.ok(&r.dir, &["push", "-q", "origin", ":refs/tags/v1"]);
    let page = bob.get(V1).body;
    assert!(page.contains("The tag is gone, so this draft can’t be published."));
    assert!(!page.contains(&publish));
    let was = submit(&mut bob, V1, &publish, &[("version", &version)]);
    assert_eq!(was.status, 422, "{}", was.body);
    assert!(was.body.contains("The tag is gone or points elsewhere"));

    // A draft can go; the tag gets another one.
    let delete = publish.replace("/publish", "/delete");
    leads_to(&submit(&mut bob, V1, &delete, &[]), LIST);
    r.git.ok(&r.dir, &["push", "-q", "origin", "refs/tags/v1"]);
    leads_to(&submit(&mut bob, &new, LIST, &[("tag", "v1")]), V1);
}
