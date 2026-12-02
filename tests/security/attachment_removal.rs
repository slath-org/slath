// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Removing attachments (SEC-09): the uploader and repository admins can,
//! others who can read get 403 and the rest 404; the bytes are gone at
//! once on every surface, a tombstone with digest, uploader, remover, and
//! time stays, pages show who removed it, and the removal is audited.

use serde_json::json;
use slath_tests::http::{Client, create_repo, create_token, csrf_token, multipart};
use slath_tests::server::{PASSWORD, TestServer};

fn png(shade: u8) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb([shade, 10, 10]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

struct Env {
    s: TestServer,
    alice: (Client, String),
    bob: (Client, String),
    carol: (Client, String),
}

fn setup() -> Env {
    let s = TestServer::start_full(&[], "");
    for u in ["alice", "bob", "carol"] {
        s.create_user(u, PASSWORD, false);
    }
    let session = |name: &str| {
        let mut c = s.login(name, PASSWORD);
        let t = create_token(&mut c, "t", &["issues:write", "repo:read", "repo:write"]);
        (c, t)
    };
    let mut alice = session("alice");
    create_repo(&mut alice.0, "alice", "pub", "public");
    create_repo(&mut alice.0, "alice", "priv", "private");
    let r = alice.0.api(
        "PUT",
        "/api/v1/repos/alice/pub/collaborators/bob",
        Some(&alice.1),
        Some(&json!({"role": "write"})),
    );
    assert!(r.status < 300, "{} {}", r.status, r.body);
    let bob = session("bob");
    let carol = session("carol");
    Env {
        s,
        alice,
        bob,
        carol,
    }
}

fn upload(u: &mut (Client, String), repo: &str, data: &[u8]) -> serde_json::Value {
    let (ct, body) = multipart(&[("file", Some("shot.png"), data)]);
    let auth = format!("Bearer {}", u.1);
    let r = u.0.request(
        "POST",
        &format!("/api/v1/repos/{repo}/attachments"),
        &[("authorization", &auth), ("cookie", "")],
        Some((&ct, body)),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    r.json()
}

fn remove(u: &mut (Client, String), repo: &str, id: &str) -> u16 {
    let t = u.1.clone();
    u.0.api(
        "DELETE",
        &format!("/api/v1/repos/{repo}/attachments/{id}"),
        Some(&t),
        None,
    )
    .status
}

#[test]
fn conf_sec_09_uploader_and_admins_remove_others_cannot() {
    let mut e = setup();
    let att = upload(&mut e.carol, "alice/pub", &png(1));
    let id = att["id"].as_str().unwrap().to_owned();
    let url = att["url"].as_str().unwrap().to_owned();
    // bob can write but isn't an admin, and didn't upload it.
    assert_eq!(remove(&mut e.bob, "alice/pub", &id), 403);
    // Anonymous visitors aren't signed in; outsiders of a private
    // repository don't see it at all.
    assert_eq!(
        e.s.client()
            .request(
                "DELETE",
                &format!("/api/v1/repos/alice/pub/attachments/{id}"),
                &[],
                None
            )
            .status,
        401
    );
    let private = upload(&mut e.alice, "alice/priv", &png(2));
    let pid = private["id"].as_str().unwrap().to_owned();
    assert_eq!(remove(&mut e.carol, "alice/priv", &pid), 404);
    // A token without issues:write can't remove even one's own.
    let ro = create_token(&mut e.carol.0, "ro", &["repo:read"]);
    let r = e.carol.0.api(
        "DELETE",
        &format!("/api/v1/repos/alice/pub/attachments/{id}"),
        Some(&ro),
        None,
    );
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(e.s.client().get(&url).status, 200);

    // The uploader can.
    assert_eq!(remove(&mut e.carol, "alice/pub", &id), 204);
    assert_eq!(
        remove(&mut e.carol, "alice/pub", &id),
        204,
        "again: unchanged"
    );
    // The admin can remove anyone's.
    let other = upload(&mut e.bob, "alice/pub", &png(3));
    let oid = other["id"].as_str().unwrap().to_owned();
    assert_eq!(remove(&mut e.alice, "alice/pub", &oid), 204);
    assert_eq!(remove(&mut e.alice, "alice/priv", &pid), 204);
}

#[test]
fn conf_sec_09_removed_bytes_are_gone_and_a_tombstone_stays() {
    let mut e = setup();
    let data = png(9);
    let att = upload(&mut e.bob, "alice/pub", &data);
    let id = att["id"].as_str().unwrap().to_owned();
    let url = att["url"].as_str().unwrap().to_owned();
    // The same bytes in another attachment share the file.
    let twin = upload(&mut e.carol, "alice/pub", &data);
    let sha = e.s.db.query_one(&format!(
        "SELECT blob_sha256 FROM attachments WHERE id = '{id}'"
    ));
    let blob = e.s.data_dir().join("blobs").join(&sha[..2]).join(&sha);
    assert!(blob.exists(), "{}", blob.display());

    // An issue shows the image, and its uploader a way to remove it.
    let t = e.bob.1.clone();
    let issue = e.bob.0.api(
        "POST",
        "/api/v1/repos/alice/pub/issues",
        Some(&t),
        Some(&json!({"title": "Shot", "body": att["markdown"]})),
    );
    assert_eq!(issue.status, 201, "{}", issue.body);
    let page = e.bob.0.get("/alice/pub/issues/1");
    let link = format!("/alice/pub/-/attachments/{id}/remove");
    assert!(page.body.contains(&link), "{}", page.body);
    assert!(!e.carol.0.get("/alice/pub/issues/1").body.contains(&link));
    assert!(e.alice.0.get("/alice/pub/issues/1").body.contains(&link));

    // Removing it through the page returns to where it was linked from.
    let form = e
        .bob
        .0
        .get_with(&link, &[("referer", "http://x.example/alice/pub/issues/1")]);
    assert_eq!(form.status, 200, "{}", form.body);
    let csrf = csrf_token(&form.body).unwrap();
    let r = e
        .bob
        .0
        .post_form(&link, &[("_csrf", &csrf), ("back", "/alice/pub/issues/1")]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(r.header("location"), Some("/alice/pub/issues/1"));

    // The URL answers 410 to readers, 404 to the rest.
    let got = e.s.client().get(&url);
    assert_eq!(got.status, 410);
    assert!(got.body.contains("Removed by @bob"), "{}", got.body);
    // The twin still has its bytes; once it goes too, so does the file.
    assert!(blob.exists());
    assert_eq!(e.s.client().get(twin["url"].as_str().unwrap()).status, 200);
    assert_eq!(
        remove(&mut e.carol, "alice/pub", twin["id"].as_str().unwrap()),
        204
    );
    assert!(!blob.exists());
    assert_eq!(
        e.s.db.query_one(&format!(
            "SELECT count(*)::text FROM blobs WHERE sha256 = '{sha}'"
        )),
        "0"
    );

    // Pages and the API show who removed it, in its place.
    let page = e.carol.0.get("/alice/pub/issues/1");
    assert!(page.body.contains("Image removed by @bob"), "{}", page.body);
    assert!(!page.body.contains(&format!("attachments/{id}/shot.png\"")));
    let t = e.carol.1.clone();
    let api = e
        .carol
        .0
        .api("GET", "/api/v1/repos/alice/pub/issues/1", Some(&t), None);
    let html = api.json()["body_html"].as_str().unwrap().to_owned();
    assert!(html.contains("Image removed by @bob"), "{html}");

    // The tombstone: digest, uploader, remover, and time.
    let row = e.s.db.query_one(&format!(
        "SELECT concat_ws(' ', blob_sha256 IS NULL, removed_sha256, \
                (SELECT name FROM namespaces n JOIN users u ON u.namespace_id = n.id WHERE u.id = uploader_id), \
                (SELECT name FROM namespaces n JOIN users u ON u.namespace_id = n.id WHERE u.id = removed_by), \
                removed_at IS NOT NULL) FROM attachments WHERE id = '{id}'"
    ));
    assert_eq!(row, format!("t {sha} bob bob t"));
    let page = e.bob.0.get(&link);
    assert!(page.body.contains("Removed by"), "{}", page.body);
    assert!(
        !page
            .body
            .contains("<form method=\"post\" action=\"/alice/pub/-/attachments")
    );

    // Audited.
    assert_eq!(
        e.s.db.query_one(&format!(
            "SELECT count(*)::text FROM audit_events WHERE action = 'attachment.removed' AND target_id = '{id}'"
        )),
        "1"
    );
}
