// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Images in brief items: each refusal on the API and MCP with the item's
//! JSON pointer, the setting that decides who may show them, what readers
//! get, removal, and what a work order's task token may fetch under its
//! content trust.

use serde_json::{Value, json};
use slath_tests::http::multipart;

use crate::work_orders::{World, bot, claimed_with, wait_revisions};

fn encoded(format: image::ImageFormat) -> Vec<u8> {
    let img = image::RgbImage::from_fn(6, 4, |x, y| image::Rgb([x as u8 * 40, y as u8 * 60, 90]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn animated_gif() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
        for i in 0..2u8 {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([i * 90, 0, 0, 255]));
            enc.encode_frame(image::Frame::new(img)).unwrap();
        }
    }
    out
}

/// Uploads `data` to `repo` (of alice) as `token`; returns the attachment.
fn upload(w: &World, token: &str, repo: &str, name: &str, data: &[u8]) -> Value {
    let (ct, body) = multipart(&[("file", Some(name), data)]);
    let auth = format!("Bearer {token}");
    let r = w.s.client().request(
        "POST",
        &format!("/api/v1/repos/alice/{repo}/attachments"),
        &[("authorization", &auth), ("cookie", "")],
        Some((&ct, body)),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    r.json()
}

fn png(w: &World, token: &str) -> String {
    upload(
        w,
        token,
        "demo",
        "shot.png",
        &encoded(image::ImageFormat::Png),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Opens merge request !2 (after issue #1) by alice from a branch `restyle` with one change
/// pushed by the agent bot; returns the change's display ID.
fn open_mr(w: &World) -> String {
    let git = slath_tests::server::GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let url = crate::work_orders::url_with(w, &w.agent);
    git.ok(p, &["init", "-q", "-b", "main"]);
    std::fs::write(p.join("README"), "demo\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "init"]);
    git.ok(p, &["switch", "-q", "-c", "restyle"]);
    std::fs::write(p.join("ui.css"), "a {}\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "Restyle links"]);
    git.ok(p, &["push", "-q", "--force", &url, "main", "restyle"]);
    let r = w.api(
        &w.alice,
        "POST",
        "/merge-requests",
        Some(json!({"source_branch": "restyle", "title": "Restyle links"})),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["number"], 2, "issue #1 has the first number");
    wait_revisions(w, 2, 1);
    let r = w.api(&w.alice, "GET", "/merge-requests/2/stack", None);
    r.json()["entries"][0]["change_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A brief whose effect (item 1) shows `media`.
fn with_media(media: Value) -> Value {
    json!({"schema": "slath-brief/2", "items": [
        {"kind": "motivation", "text": "Links were hard to see."},
        {"kind": "effect", "text": "Links are underlined.", "media": media}]})
}

fn write(w: &World, token: &str, change: &str, body: &Value) -> slath_tests::http::Resp {
    w.api(
        token,
        "POST",
        &format!("/merge-requests/2/changes/{change}/briefs"),
        Some(body.clone()),
    )
}

/// The same through MCP's `write_change_brief`: the problem it returns.
fn write_mcp(w: &World, token: &str, change: &str, body: &Value) -> Value {
    let args = json!({"ns": "alice", "repo": "demo", "number": 2, "change": change, "body": body});
    let r = w.s.client().api_with(
        "POST",
        "/api/mcp",
        Some(token),
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "write_change_brief", "arguments": args}})),
        &[
            ("accept", "application/json, text/event-stream"),
            ("mcp-protocol-version", "2025-06-18"),
        ],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let result = r.json()["result"].clone();
    assert_eq!(result["isError"], true, "{result}");
    result["structuredContent"].clone()
}

/// The error codes and fields of a 422 problem.
fn codes(problem: &Value) -> Vec<(String, String)> {
    assert_eq!(problem["status"], 422, "{problem}");
    problem["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["code"].as_str().unwrap_or_default().to_owned(),
                e["field"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn refused(r: &slath_tests::http::Resp) -> Vec<(String, String)> {
    assert_eq!(r.status, 422, "{}", r.body);
    codes(&r.json())
}

#[test]
fn conf_agent_27_every_refusal_names_the_item_on_the_api_and_mcp() {
    let w = World::start_with("[limits]\nbrief_item_media = 2\nbrief_revision_media = 3\n");
    let change = open_mr(&w);
    let mut a = w.s.login("alice", slath_tests::server::PASSWORD);
    let r = slath_tests::http::create_repo(&mut a, "alice", "other", "private");
    assert!(r.status < 400, "{}", r.body);
    let elsewhere = upload(
        &w,
        &w.alice,
        "other",
        "x.png",
        &encoded(image::ImageFormat::Png),
    );
    let bobs = png(&w, &w.bob);
    let text = upload(&w, &w.alice, "demo", "notes.txt", b"just text\n");
    let animated = upload(&w, &w.alice, "demo", "a.gif", &animated_gif());
    let mine: Vec<String> = (0..4).map(|_| png(&w, &w.alice)).collect();
    let id = |v: &Value| v["id"].as_str().unwrap().to_owned();
    let one = |id: &str| json!([{"id": id, "alt": "The link, underlined"}]);
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "other repository",
            with_media(one(&id(&elsewhere))),
            "attachment",
            "/items/1/media/0/id",
        ),
        (
            "other uploader",
            with_media(one(&bobs)),
            "attachment",
            "/items/1/media/0/id",
        ),
        (
            "not an ID",
            with_media(one("shot.png")),
            "attachment",
            "/items/1/media/0/id",
        ),
        (
            "missing alt",
            with_media(json!([{"id": mine[0], "alt": "  "}])),
            "alt",
            "/items/1/media/0/alt",
        ),
        (
            "not an image",
            with_media(one(&id(&text))),
            "format",
            "/items/1/media/0/id",
        ),
        (
            "animated",
            with_media(one(&id(&animated))),
            "animated",
            "/items/1/media/0/id",
        ),
        (
            "role outside effects",
            json!({"schema": "slath-brief/2", "items": [{"kind": "verification",
                "text": "Looked at it", "media": [{"id": mine[0], "alt": "x", "role": "after"}]}]}),
            "role",
            "/items/0/media/0/role",
        ),
        (
            "per item",
            with_media(json!(
                mine[..3]
                    .iter()
                    .map(|m| json!({"id": m, "alt": "x"}))
                    .collect::<Vec<_>>()
            )),
            "too_many",
            "/items/1/media",
        ),
    ];
    for (what, body, code, pointer) in &cases {
        let r = write(&w, &w.alice, &change, body);
        let errors = refused(&r);
        assert!(
            errors.contains(&((*code).to_owned(), (*pointer).to_owned())),
            "{what}: {errors:?}"
        );
        let mcp = codes(&write_mcp(&w, &w.alice, &change, body));
        assert_eq!(mcp, errors, "{what} (MCP)");
    }
    // Nothing refused was kept.
    let r = w.api(
        &w.alice,
        "GET",
        &format!("/merge-requests/2/changes/{change}/briefs"),
        None,
    );
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 0);

    // The revision's briefs together: 2 on the change, then 2 more on
    // the merge request's own brief is 4 of 3.
    let two = json!(
        mine[..2]
            .iter()
            .map(|m| json!({"id": m, "alt": "x"}))
            .collect::<Vec<_>>()
    );
    assert_eq!(write(&w, &w.alice, &change, &with_media(two)).status, 201);
    let more = json!(
        mine[2..]
            .iter()
            .map(|m| json!({"id": m, "alt": "x"}))
            .collect::<Vec<_>>()
    );
    let r = w.api(
        &w.alice,
        "POST",
        "/merge-requests/2/briefs",
        Some(with_media(more)),
    );
    assert_eq!(refused(&r), [("too_many".to_owned(), "/items".to_owned())]);
    // Editing the change's own brief replaces its images: still within.
    let swapped = json!(
        mine[1..]
            .iter()
            .map(|m| json!({"id": m, "alt": "x"}))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        write(&w, &w.alice, &change, &with_media(swapped)).status,
        422
    );
    let r = write(
        &w,
        &w.alice,
        &change,
        &with_media(json!([{"id": mine[3], "alt": "x"}])),
    );
    assert_eq!(r.status, 201, "{}", r.body);
}

#[test]
fn conf_agent_27_claim_media_decides_who_shows_images() {
    let w = World::start();
    let change = open_mr(&w);
    let r = w.api(&w.alice, "GET", "", None);
    assert_eq!(r.json()["claim_media"], "everyone");
    // By default the bot may.
    let shot = png(&w, &w.agent);
    let body = with_media(json!([{"id": shot, "alt": "Links, underlined", "role": "after"}]));
    assert_eq!(write(&w, &w.agent, &change, &body).status, 201);

    let set = |v: &str| {
        let r = w.api(&w.alice, "PATCH", "", Some(json!({"claim_media": v})));
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["claim_media"], v);
    };
    // Only admins change it.
    let r = w.api(&w.bob, "PATCH", "", Some(json!({"claim_media": "off"})));
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w.api(&w.alice, "PATCH", "", Some(json!({"claim_media": "bots"})));
    assert_eq!(r.status, 422, "{}", r.body);

    set("people");
    assert_eq!(
        refused(&write(&w, &w.agent, &change, &body)),
        [("media".to_owned(), "/items/1/media".to_owned())]
    );
    assert_eq!(
        codes(&write_mcp(&w, &w.agent, &change, &body)),
        [("media".to_owned(), "/items/1/media".to_owned())]
    );
    let mine = png(&w, &w.alice);
    let by_alice = with_media(json!([{"id": mine, "alt": "Links"}]));
    assert_eq!(write(&w, &w.alice, &change, &by_alice).status, 201);
    // Text alone is still fine for bots.
    let plain = json!({"schema": "slath-brief/2", "items": [{"kind": "motivation", "text": "x"}]});
    assert_eq!(write(&w, &w.agent, &change, &plain).status, 201);

    set("off");
    assert_eq!(
        refused(&write(&w, &w.alice, &change, &by_alice)),
        [("media".to_owned(), "/items/1/media".to_owned())]
    );
}

#[test]
fn conf_agent_27_readers_get_each_image_and_removal_leaves_a_tombstone() {
    let w = World::start();
    let change = open_mr(&w);
    let before = png(&w, &w.agent);
    let after = png(&w, &w.agent);
    let body = with_media(json!([
        {"id": before, "alt": "Links in grey", "role": "before"},
        {"id": after, "alt": "Links underlined", "role": "after"}]));
    let r = write(&w, &w.agent, &change, &body);
    assert_eq!(r.status, 201, "{}", r.body);
    let media = r.json()["items"][1]["media"].clone();
    assert_eq!(media[0]["role"], "before");
    assert_eq!(media[1]["alt"], "Links underlined");
    assert_eq!(media[1]["content_type"], "image/png");
    assert_eq!(media[1]["uploader"], "agent");
    assert_eq!(media[1]["origin"], "bot");
    assert_eq!(media[1]["untrusted_content"], true);
    assert_eq!(media[1]["sha256"].as_str().unwrap().len(), 64);
    let url = media[1]["url"].as_str().unwrap().to_owned();
    assert_eq!(url, format!("/api/v1/repos/alice/demo/attachments/{after}"));
    // A reader fetches the bytes with a token; others don't see them.
    let r = w.s.client().api("GET", &url, Some(&w.carol), None);
    assert_eq!(r.status, 200, "{}", r.body);
    let dave = crate::work_orders::token(&w.s, "dave", &["repo:read"]);
    assert_eq!(w.s.client().api("GET", &url, Some(&dave), None).status, 404);
    // A reader can't take an image into their own claim.
    let carols = with_media(json!([{"id": after, "alt": "x"}]));
    assert_eq!(write(&w, &w.alice, &change, &carols).status, 422);

    // A second edit drops the before image; removing the after image
    // shows in both edits.
    let r = write(
        &w,
        &w.agent,
        &change,
        &with_media(json!([{"id": after, "alt": "Links underlined", "role": "after"}])),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.api(&w.agent, "DELETE", &format!("/attachments/{after}"), None);
    assert_eq!(r.status, 204, "{}", r.body);
    let r = w.api(
        &w.carol,
        "GET",
        &format!("/merge-requests/2/changes/{change}/briefs"),
        None,
    );
    let edits = r.json()["items"].as_array().unwrap().clone();
    assert_eq!(edits.len(), 2);
    for (edit, k) in [(&edits[0], 0), (&edits[1], 1)] {
        let m = &edit["items"][1]["media"][k];
        assert_eq!(m["id"], after.as_str());
        assert_eq!(m["removed"]["by"], "agent", "{m}");
        assert!(m.get("alt").is_none() && m.get("url").is_none(), "{m}");
    }
    assert_eq!(
        w.s.client().api("GET", &url, Some(&w.carol), None).status,
        410
    );
    // A removed image can't be shown again.
    assert_eq!(write(&w, &w.agent, &change, &body).status, 422);
}

/// The bytes of attachment `id` for `token`: the status.
fn fetch(w: &World, token: &str, id: &str) -> u16 {
    w.s.client()
        .api(
            "GET",
            &format!("/api/v1/repos/alice/demo/attachments/{id}"),
            Some(token),
            None,
        )
        .status
}

#[test]
fn conf_agent_27_task_tokens_fetch_images_by_their_content_trust() {
    let w = World::start();
    // Claimed first: it pushes its own main.
    let (_c, task, _g, _d) = claimed_with(&w, json!({"content_trust": "writers"}));
    let change = open_mr(&w);
    // A brief image by the agent (a writer), a reviewer's comment image
    // by bob (a writer), and one by carol (a member).
    let shot = png(&w, &w.agent);
    let body = with_media(json!([{"id": shot, "alt": "Links underlined"}]));
    assert_eq!(write(&w, &w.agent, &change, &body).status, 201);
    let comment_image = |token: &str| {
        let a = upload(
            &w,
            token,
            "demo",
            "c.png",
            &encoded(image::ImageFormat::Png),
        );
        let r = w.api(
            token,
            "POST",
            "/merge-requests/2/comments",
            Some(json!({"body": format!("Looks like this: {}", a["markdown"].as_str().unwrap())})),
        );
        assert_eq!(r.status, 201, "{}", r.body);
        a["id"].as_str().unwrap().to_owned()
    };
    let bobs = comment_image(&w.bob);
    let carols = comment_image(&w.carol);

    // At `writers`, the token reads the writers' images by the URLs in
    // the JSON, and gets 404 for the member's.
    let r = w.api(
        &task,
        "GET",
        &format!("/merge-requests/2/changes/{change}/briefs"),
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let m = &r.json()["items"][0]["items"][1]["media"][0];
    let url = m["url"].as_str().unwrap().to_owned();
    let r = w.s.client().api("GET", &url, Some(&task), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(fetch(&w, &task, &bobs), 200);
    assert_eq!(fetch(&w, &task, &carols), 404);
    // The member's comment, with the link to its image, is a placeholder
    // that says why.
    let r = w.api(&task, "GET", "/merge-requests/2/comments", None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&carols), "{}", r.body);
    let v = r.json();
    let items = v
        .as_array()
        .or_else(|| v["items"].as_array())
        .unwrap()
        .clone();
    assert!(
        items.iter().any(|c| c["withheld"] == true
            && c["reason"] == "content_trust"
            && c["origin"] == "member"),
        "{items:?}"
    );
    // People see them all.
    assert_eq!(fetch(&w, &w.alice, &carols), 200);

    // A bot with the read role stands below writers too.
    let reader = bot(&w.s, "alice", "reader", "repo:read,issues:write");
    let r = w.api(
        &w.alice,
        "PUT",
        "/collaborators/reader",
        Some(json!({"role": "read"})),
    );
    assert!(r.status < 300, "{}", r.body);
    let readers = upload(
        &w,
        &reader,
        "demo",
        "r.png",
        &encoded(image::ImageFormat::Png),
    );
    assert_eq!(fetch(&w, &task, readers["id"].as_str().unwrap()), 404);
    assert_eq!(fetch(&w, &w.carol, readers["id"].as_str().unwrap()), 200);
}

/// Pushes a second version of !2's change: rebased onto a newer main.
fn second_version(w: &World) {
    let git = slath_tests::server::GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let url = crate::work_orders::url_with(w, &w.agent);
    git.ok(p, &["clone", "-q", &url, "."]);
    git.ok(p, &["switch", "-q", "main"]);
    std::fs::write(p.join("NEWS"), "news\n").unwrap();
    git.ok(p, &["add", "-A"]);
    git.ok(p, &["commit", "-q", "-m", "News"]);
    git.ok(p, &["switch", "-q", "restyle"]);
    git.ok(p, &["rebase", "-q", "main"]);
    git.ok(p, &["push", "-q", "--force", &url, "main", "restyle"]);
    wait_revisions(w, 2, 2);
}

#[test]
fn conf_agent_27_the_change_page_shows_images_under_their_items() {
    let w = World::start();
    let change = open_mr(&w);
    let [before, after, whole] = [0, 1, 2].map(|_| png(&w, &w.agent));
    let body = json!({"schema": "slath-brief/2", "items": [
        {"kind": "motivation", "text": "Links were hard to see.",
         "media": [{"id": whole, "alt": "The page as a whole"}]},
        {"kind": "effect", "text": "Links are underlined.", "anchors": [{"path": "ui.css"}],
         "media": [{"id": before, "alt": "Grey links", "role": "before"},
                   {"id": after, "alt": "Underlined links", "role": "after"}]}]});
    assert_eq!(write(&w, &w.agent, &change, &body).status, 201);
    let page = format!("/alice/demo/merge-requests/2/changes/{change}");
    let mut carol = w.s.login("carol", slath_tests::server::PASSWORD);
    let shown = carol.get(&page).body;
    // Effects' images under Before and After, side by side where they
    // fit; others under the text; each a link to the full image.
    let sides = shown.split("class=\"brief-sides\"").nth(1).unwrap();
    let (b, a) = sides.split_once("<strong>After</strong>").unwrap();
    assert!(b.contains("alt=\"Grey links\""), "{shown}");
    assert!(a.contains("alt=\"Underlined links\""), "{shown}");
    assert!(!sides.contains("The page as a whole"), "{shown}");
    assert!(
        shown.contains(&format!("<a href=\"/alice/demo/attachments/{whole}/")),
        "{shown}"
    );
    // Readers don't get to remove them; their uploader does.
    assert!(!shown.contains("Remove image"), "{shown}");
    let r = w.api(&w.agent, "DELETE", &format!("/attachments/{before}"), None);
    assert_eq!(r.status, 204, "{}", r.body);
    let shown = carol.get(&page).body;
    assert!(shown.contains("Image removed by @agent"), "{shown}");
    assert!(!shown.contains("alt=\"Grey links\""), "{shown}");
    let alice =
        w.s.login("alice", slath_tests::server::PASSWORD)
            .get(&page)
            .body;
    assert!(
        alice.contains(&format!("/-/attachments/{after}/remove")),
        "admins remove any\n{alice}"
    );

    // A new version carries the effect without its images, linking them.
    second_version(&w);
    let v2 = carol.get(&page).body;
    assert!(v2.contains("· from v1</span>"), "{v2}");
    assert!(
        v2.contains(&format!(
            "<a href=\"{page}?rev=1#brief-item-1\">2 images on version 1</a>"
        )),
        "{v2}"
    );
    assert!(!v2.contains("Underlined links"), "{v2}");

    // Comparing with a brief of its own lists the images removed, by
    // digest and role: the same picture uploaded again as After, with
    // other words, is the same image.
    let newer = png(&w, &w.agent);
    let body = json!({"schema": "slath-brief/2", "items": [
        {"kind": "motivation", "text": "Links were hard to see.",
         "media": [{"id": whole, "alt": "The page as a whole"}]},
        {"kind": "effect", "text": "Links are underlined.",
         "media": [{"id": newer, "alt": "Underlined, again", "role": "after"}]}]});
    assert_eq!(write(&w, &w.agent, &change, &body).status, 201);
    let cmp = carol.get(&format!("{page}?from=1")).body;
    assert!(cmp.contains("Brief changed"), "{cmp}");
    assert!(
        cmp.contains("<span class=\"visually-hidden\">Removed: </span>Before image: Grey links"),
        "{cmp}"
    );
    assert!(!cmp.contains("After image"), "{cmp}");
    assert!(!cmp.contains("Image: The page as a whole"), "{cmp}");
}

/// Sends the brief form of `page` as multipart, with `files` as
/// `(field, name, bytes)`.
fn submit_multipart(
    c: &mut slath_tests::http::Client,
    page: &str,
    fields: &[(&str, &str)],
    files: &[(&str, &str, &[u8])],
) -> slath_tests::http::Resp {
    let token = slath_tests::http::csrf_token(&c.get(page).body).unwrap();
    let mut parts: Vec<(&str, Option<&str>, &[u8])> = vec![("_csrf", None, token.as_bytes())];
    parts.extend(fields.iter().map(|(k, v)| (*k, None, v.as_bytes())));
    parts.extend(files.iter().map(|(k, n, d)| (*k, Some(*n), *d)));
    let (ct, body) = multipart(&parts);
    c.request("POST", page, &[], Some((&ct, body)))
}

#[test]
fn conf_agent_27_the_form_attaches_images_without_javascript() {
    let w = World::start();
    let change = open_mr(&w);
    let page = format!("/alice/demo/merge-requests/2/changes/{change}");
    let form = format!("{page}/brief");
    let mut alice = w.s.login("alice", slath_tests::server::PASSWORD);
    let png = encoded(image::ImageFormat::Png);
    // Choosing an image shows the form again with it, asking what it
    // shows, and saves nothing yet.
    let r = submit_multipart(
        &mut alice,
        &form,
        &[("item-motivation-0-text", "Links were hard to see.")],
        &[("item-motivation-0-files", "shot.png", &png)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("Image 1: what it shows"), "{}", r.body);
    assert!(
        r.body.contains("id=\"item-motivation-0-media-0-alt\" name=\"item-motivation-0-media-0-alt\" rows=\"2\" autocomplete=\"off\" autofocus"),
        "{}",
        r.body
    );
    assert!(
        !r.body.contains("name=\"item-motivation-0-media-0-role\""),
        "only effects"
    );
    let id = r
        .body
        .split("name=\"item-motivation-0-media-0-id\" value=\"")
        .nth(1)
        .and_then(|x| x.split('"').next())
        .unwrap()
        .to_owned();
    let briefs = format!("/merge-requests/2/changes/{change}/briefs");
    assert_eq!(
        w.api(&w.alice, "GET", &briefs, None).json()["items"],
        json!([])
    );
    // Saving without describing it shows the error at its field.
    let base = [
        ("item-motivation-0-text", "Links were hard to see."),
        ("item-motivation-0-media-0-id", id.as_str()),
    ];
    let r = submit_multipart(&mut alice, &form, &base, &[]);
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        r.body
            .contains("id=\"item-motivation-0-media-0-alt-error\""),
        "{}",
        r.body
    );
    let mut described = base.to_vec();
    described.push(("item-motivation-0-media-0-alt", "Grey links on white"));
    let r = submit_multipart(&mut alice, &form, &described, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let shown = alice.get(&page).body;
    assert!(
        shown.contains("alt=\"Grey links on white\"") && shown.contains(&id),
        "{shown}"
    );
    assert!(shown.contains("Remove image"), "{shown}");
    // A reader sees it without the remove link.
    let carol =
        w.s.login("carol", slath_tests::server::PASSWORD)
            .get(&page)
            .body;
    assert!(carol.contains("alt=\"Grey links on white\""), "{carol}");
    assert!(!carol.contains("Remove image"), "{carol}");
    // Leaving it out drops it from the next edit.
    let mut dropped = described.clone();
    dropped.push(("item-motivation-0-media-0-drop", "1"));
    assert_eq!(
        submit_multipart(&mut alice, &form, &dropped, &[]).status,
        303
    );
    let r = w.api(&w.alice, "GET", &briefs, None);
    assert!(
        r.json()["items"][0]["items"][0].get("media").is_none(),
        "{}",
        r.body
    );
    // An animated image is refused at the item's file field.
    let r = submit_multipart(
        &mut alice,
        &form,
        &[("item-motivation-0-text", "x")],
        &[("item-motivation-0-files", "a.gif", &animated_gif())],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = submit_multipart(
        &mut alice,
        &form,
        &[
            ("item-motivation-0-text", "x"),
            (
                "item-motivation-0-media-0-id",
                r.body
                    .split("name=\"item-motivation-0-media-0-id\" value=\"")
                    .nth(1)
                    .and_then(|x| x.split('"').next())
                    .unwrap(),
            ),
            ("item-motivation-0-media-0-alt", "Blinking"),
        ],
        &[],
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("animated ones aren"), "{}", r.body);
}
