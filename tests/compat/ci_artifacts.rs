// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI jobs keep, for people and for later jobs of the run.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slath_tests::http::{Resp, create_token, csrf_token, form_encode, submit};
use slath_tests::server::{GitClient, PASSWORD, slath_bin};

use crate::ci_reports::{end, report};
use crate::ci_runs::settled;
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::eventually;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\nmax_artifact_bytes_per_repo = 5000\n\
    [limits]\nci_task_wait = \"1s\"\nci_artifact_bytes = 4000\nci_artifacts_per_run = 3\n";

const TWO: &str = "\
on: push
jobs:
  a: {runs-on: linux, steps: [{run: a}]}
  b: {runs-on: linux, needs: a, steps: [{run: b}]}
";

pub(crate) fn hash(content: &[u8]) -> String {
    let hash = Sha256::digest(content);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A job that a runner works on.
pub(crate) struct Work<'a> {
    pub(crate) w: &'a World,
    pub(crate) runner: &'a str,
    pub(crate) task: Value,
}

impl Work<'_> {
    fn call(&self, method: &str, rest: &str, body: Option<Vec<u8>>) -> Resp {
        let id = self.task["id"].as_str().unwrap();
        let path = format!("/api/runner/v1/tasks/{id}/artifacts{rest}");
        let credential = format!("Bearer {}", self.runner);
        let headers = [
            ("slath-runner-protocol", "1"),
            ("authorization", &*credential),
        ];
        let body = body.map(|body| ("application/octet-stream", body));
        self.w.s.client().request(method, &path, &headers, body)
    }

    pub(crate) fn keep(&self, name: &str, content: &[u8], more: &[(&str, &str)]) -> Resp {
        let hash = hash(content);
        let mut fields = vec![("name", name), ("sha256", &*hash)];
        // What's given counts.
        fields.retain(|(name, _)| !more.iter().any(|(other, _)| name == other));
        fields.extend(more);
        let query = format!("?{}", form_encode(&fields));
        self.call("POST", &query, Some(content.to_vec()))
    }
}

/// What the run has, as somebody sees it.
fn artifacts(w: &World, token: &str, run: u32) -> Vec<(String, u64)> {
    let run = w.api(token, "GET", &format!("/runs/{run}"), None).json();
    let all = run["artifacts"].as_array().unwrap().iter();
    let short = |a: &Value| (a["name"].as_str().unwrap().to_owned(), a["size"].as_u64());
    all.map(short)
        .map(|(name, size)| (name, size.unwrap()))
        .collect()
}

/// The files that are stored.
fn files(w: &World) -> BTreeSet<String> {
    let all = w.s.data_dir().join("ci/artifacts");
    let parts = std::fs::read_dir(all).unwrap().map(Result::unwrap);
    let parts = parts.filter(|part| part.file_name() != "tmp");
    let files = parts.flat_map(|part| std::fs::read_dir(part.path()).unwrap());
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.collect()
}

fn png() -> Vec<u8> {
    let image = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 10, 10]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn conf_ci_04_artifacts_are_for_people_and_later_jobs() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (runner, other) = (register(&w, &json!({})), register(&w, &json!({})));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let task = next(&w.s, &runner);
    let a = Work {
        w: &w,
        runner: &runner,
        task: task.clone(),
    };
    let kept = a.keep("build", b"PK all of it", &[]);
    assert_eq!(kept.status, 200, "{}", kept.body);
    let image = png();
    let kept = a.keep("shot", &image, &[("file", "shot.png"), ("days", "400")]);
    assert_eq!(kept.json()["sha256"], hash(&image));
    // As if the answer had got lost.
    assert_eq!(a.keep("build", b"PK all of it", &[]).status, 200);

    let why = |r: &Resp| -> String {
        assert_eq!(r.status, 422, "{}", r.body);
        let error = &r.json()["errors"][0];
        format!("{} {}", error["field"], error["code"]).replace('"', "")
    };
    assert_eq!(why(&a.keep("build", b"another", &[])), "name taken");
    assert_eq!(why(&a.keep("a/b", b"x", &[])), "name invalid");
    assert_eq!(why(&a.keep("a\u{202e}b", b"x", &[])), "name invalid");
    assert_eq!(why(&a.keep("x", b"x", &[("file", "../x")])), "file invalid");
    assert_eq!(
        why(&a.keep("x", b"x", &[("sha256", &hash(b"y"))])),
        "sha256 mismatch"
    );
    assert_eq!(why(&a.keep("x", &[0; 4001], &[])), "size too_large");
    assert_eq!(
        a.keep("build", b"PK new", &[("overwrite", "true")]).status,
        200
    );
    a.keep("notes", b"", &[("file", "notes.txt")]);
    assert_eq!(why(&a.keep("one-more", b"x", &[])), "name too_many");
    // Nothing of what was refused or replaced is left.
    let expected = [&b"PK new"[..], &image, b""].map(hash);
    assert_eq!(files(&w), expected.into());

    let expected = [("build", 6), ("notes", 0), ("shot", image.len() as u64)];
    let expected = expected.map(|(name, size)| (name.to_owned(), size));
    assert_eq!(artifacts(&w, &w.carol, 1), expected);

    // Only the runner that has the job gets them, and only while it does.
    let stranger = Work {
        w: &w,
        runner: &other,
        task,
    };
    assert_eq!(stranger.call("GET", "", None).status, 404);
    assert_eq!(stranger.keep("x", b"x", &[]).status, 404);
    report(&w.s, &runner, &a.task, &end("success"));
    settled(&w.s);
    assert_eq!(a.keep("x", b"x", &[]).status, 404);
    let b = Work {
        w: &w,
        runner: &other,
        task: next(&w.s, &other),
    };
    let all = b.call("GET", "", None).json()["artifacts"].clone();
    assert_eq!(
        (&all[0]["name"], &all[0]["file"]),
        (&json!("build"), &Value::Null)
    );
    assert_eq!(all[2]["file"], "shot.png");
    let id = all[2]["id"].as_str().unwrap();
    assert_eq!(b.call("GET", &format!("/{id}"), None).bytes, image);
    assert_eq!(b.call("GET", "/nothing", None).status, 404);

    // The API gives them whole and in parts, always as a download, and
    // nothing to those who can't see the run.
    let get = |token: Option<&str>, name: &str, range: &[(&str, &str)]| {
        let path = format!("/api/v1/repos/alice/demo/runs/1/artifacts/{name}");
        w.s.client().api_with("GET", &path, token, None, range)
    };
    let file = get(Some(&w.carol), "shot", &[]);
    assert_eq!(file.bytes, image);
    assert_eq!(
        file.header("content-type"),
        Some("application/octet-stream")
    );
    let name = file.header("content-disposition").unwrap();
    assert!(
        name.starts_with("attachment; filename=\"shot.png\""),
        "{name}"
    );
    let policy = file.header("content-security-policy");
    assert_eq!(policy, Some("sandbox; default-src 'none'"));
    let part = get(Some(&w.carol), "build", &[("range", "bytes=3-")]);
    assert_eq!((part.status, part.body.as_str()), (206, "new"));
    let mut dave = w.s.login("dave", PASSWORD);
    let dave = create_token(&mut dave, "read", &["repo:read"]);
    let statuses = [None, Some(&*dave)].map(|token| get(token, "build", &[]).status);
    assert_eq!(statuses, [404, 404]);

    // Whoever can cancel the run can delete them.
    let delete = |token: &str| {
        w.api(token, "DELETE", "/runs/1/artifacts/build", None)
            .status
    };
    assert_eq!(
        (delete(&w.carol), delete(&w.bob), delete(&w.bob)),
        (403, 204, 404)
    );
    assert_eq!(files(&w), [&image[..], b""].map(hash).into());
    let audited = "SELECT count(*)::text FROM audit_events WHERE action = 'ci.artifact_removed'";
    assert_eq!(w.s.db.query_one(audited), "1");
}

#[test]
fn conf_ci_04_artifacts_are_on_the_page_of_the_run() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let named = TWO.replace("a: {runs-on", "a: {name: Build it, runs-on");
    push(&w, &git, &tmp.path().join("work"), &named);
    let work = Work {
        w: &w,
        runner: &runner,
        task: next(&w.s, &runner),
    };
    let image = png();
    work.keep("build", b"PK all of it", &[]);
    work.keep("shot", &image, &[("file", "shot.png")]);

    // Always a download, and an image is shown as well.
    let run = "/alice/demo/runs/1";
    let at = |rest: &str| format!("{run}/artifacts/{rest}");
    let mut carol = w.s.login("carol", PASSWORD);
    let page = carol.get(run).body;
    for part in [
        "<h2 id=\"artifacts-title\">2 artifacts</h2>",
        "href=\"/alice/demo/runs/1/artifacts/build\" download=\"build.zip\"",
        "src=\"/alice/demo/runs/1/artifacts/shot/preview\"",
        // The job by its name, as in the list of jobs.
        "from <a href=\"/alice/demo/runs/1/jobs/a\"><bdi>Build it</bdi></a>",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("Delete"));
    let file = carol.get(&at("shot"));
    assert_eq!(file.bytes, image);
    let name = file.header("content-disposition").unwrap();
    assert!(name.starts_with("attachment;"), "{name}");
    let shown = carol.get(&at("shot/preview"));
    assert_eq!(
        (shown.status, shown.header("content-type")),
        (200, Some("image/png"))
    );
    assert_eq!(carol.get(&at("build/preview")).status, 404);
    let mut dave = w.s.login("dave", PASSWORD);
    for path in [at("build"), at("shot/preview")] {
        assert_eq!(dave.get(&path).status, 404);
        assert_eq!(w.s.client().get(&path).status, 404);
    }

    // A reader can't delete any, not even with a form of their own.
    let token = csrf_token(&page).unwrap();
    let r = carol.post_form(&at("shot/delete"), &[("_csrf", &token)]);
    assert_eq!(r.status, 403);
    let mut bob = w.s.login("bob", PASSWORD);
    let r = submit(&mut bob, run, &at("shot/delete"), &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(files(&w), [hash(b"PK all of it")].into());
}

#[test]
fn conf_ci_04_the_oldest_artifacts_make_room() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    let work = |number: u32| {
        let workflow = format!("# {number}\n{TWO}");
        push(&w, &git, &tmp.path().join("work"), &workflow);
        Work {
            w: &w,
            runner: &runner,
            task: next(&w.s, &runner),
        }
    };
    let finish = |work: &Work<'_>| {
        report(&w.s, &runner, &work.task, &end("failure"));
        settled(&w.s);
    };
    let has = |run: u32| -> Vec<String> {
        artifacts(&w, &w.carol, run)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    let first = work(1);
    assert_eq!(first.keep("old", &[1; 2000], &[]).status, 200);
    assert_eq!(first.keep("newer", &[2; 2000], &[]).status, 200);
    // They're of a run that hasn't ended.
    let r = first.keep("third", &[3; 2000], &[]);
    assert_eq!(
        (r.status, &r.json()["errors"][0]["code"]),
        (422, &json!("no_room"))
    );
    finish(&first);

    let second = work(2);
    // An external run doesn't push out what others have made.
    w.s.db
        .execute("UPDATE ci_jobs SET trust = 'external' WHERE finished_at IS NULL");
    w.s.db
        .execute("UPDATE workflow_runs SET trust = 'external' WHERE finished_at IS NULL");
    let r = second.keep("outside", &[4; 2000], &[]);
    assert_eq!(r.json()["errors"][0]["code"], "no_room");
    assert_eq!(second.keep("outside", &[4; 1000], &[]).status, 200);
    assert_eq!(has(1), ["newer", "old"]);
    finish(&second);

    // One of the team does, and only as much as it needs.
    let third = work(3);
    assert_eq!(third.keep("new", &[5; 1500], &[]).status, 200);
    assert_eq!(
        (has(1), has(2)),
        (vec!["newer".to_owned()], vec!["outside".to_owned()])
    );
    assert_eq!(files(&w).len(), 3);
}

#[test]
fn conf_ci_04_artifacts_are_kept_for_so_many_days() {
    let mut w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let runner = register(&w, &json!({}));
    push(&w, &git, &tmp.path().join("work"), TWO);
    let work = Work {
        w: &w,
        runner: &runner,
        task: next(&w.s, &runner),
    };
    work.keep("usual", b"1", &[]);
    work.keep("short", b"2", &[("days", "3")]);
    work.keep("long", b"3", &[("days", "400")]);
    let days = "SELECT string_agg(name || ' ' || extract(day FROM expires_at - created_at), ', '
        ORDER BY name) FROM ci_artifacts";
    assert_eq!(w.s.db.query_one(days), "long 30, short 3, usual 30");

    w.s.db
        .execute("UPDATE ci_artifacts SET expires_at = now() WHERE name = 'short'");
    assert_eq!(artifacts(&w, &w.carol, 1).len(), 2);
    // Its name is free again, before anything has cleaned up.
    assert_eq!(work.keep("short", b"4", &[]).status, 200);
    w.s.db
        .execute("UPDATE ci_artifacts SET expires_at = now() WHERE name = 'short'");
    let path = "/runs/1/artifacts/short";
    assert_eq!(w.api(&w.carol, "GET", path, None).status, 404);
    // Files that nothing refers to go, too, but not what's just arriving.
    let all = w.s.data_dir().join("ci/artifacts");
    let long_ago = SystemTime::now() - Duration::from_secs(7200);
    let make_old = |name: &str| {
        let path = all.join(&name[..2]).join(name);
        let file = std::fs::File::options().append(true).open(path).unwrap();
        file.set_modified(long_ago).unwrap();
    };
    for name in files(&w) {
        make_old(&name);
    }
    let (left, new) = (hash(b"left"), hash(b"new"));
    for name in [&left, &new] {
        std::fs::create_dir_all(all.join(&name[..2])).unwrap();
        std::fs::write(all.join(&name[..2]).join(name), "x").unwrap();
    }
    make_old(&left);
    w.s.stop();
    w.s.start_again(&slath_bin()).unwrap();
    let expected = BTreeSet::from([hash(b"1"), hash(b"3"), new]);
    eventually(&w.s, "old artifacts are removed", || files(&w) == expected);
    assert_eq!(
        w.s.db.query_one("SELECT count(*)::text FROM ci_artifacts"),
        "2"
    );
}
