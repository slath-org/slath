// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-side ref writes: compare-and-swap updates and merge request pins.
//! They need a system Git at `/usr/bin/git` (or `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::Duration;

use slath_core::ids::{MergeRequestId, RunId};
use slath_git::args::RefName;
use slath_git::browse::{RefKind, resolve_ref_path};
use slath_git::refs::{self, RefUpdateError};
use slath_git::storage::resolve_commit_prefix;
use slath_git::{ObjectId, ObjectReader, Runner, RunnerConfig};

struct Fixture {
    _dir: tempfile::TempDir,
    runner: Runner,
    repo: PathBuf,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("git-home");
    std::fs::create_dir(&home).unwrap();
    let mut cfg = RunnerConfig::new(
        std::env::var_os("SLATH_TEST_GIT")
            .map_or_else(|| PathBuf::from("/usr/bin/git"), PathBuf::from),
        home,
    );
    cfg.read_timeout = Duration::from_secs(20);
    let runner = Runner::new(cfg).unwrap();
    let repo = dir.path().join("repo.git");
    runner
        .repo(&repo)
        .args(["init", "--bare", "--quiet", "--initial-branch=main"])
        .run()
        .await
        .unwrap();
    Fixture {
        _dir: dir,
        runner,
        repo,
    }
}

/// A commit with one file whose content is `text`, on top of `parent`.
async fn commit(f: &Fixture, text: &str, parent: Option<&ObjectId>) -> ObjectId {
    let run = |args: Vec<String>, stdin: Vec<u8>| {
        let inv = f.runner.repo(&f.repo).args(args).stdin(stdin);
        async move {
            let out = inv.run().await.unwrap();
            ObjectId::parse(out.stdout.trim_ascii_end()).unwrap()
        }
    };
    let blob = run(
        vec!["hash-object".into(), "-w".into(), "--stdin".into()],
        text.as_bytes().to_vec(),
    )
    .await;
    let tree = run(
        vec!["mktree".into()],
        format!("100644 blob {}\tfile.txt\n", blob.as_str()).into_bytes(),
    )
    .await;
    let mut args: Vec<String> = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@example.org",
        "commit-tree",
    ]
    .map(str::to_owned)
    .to_vec();
    args.push(tree.as_str().to_owned());
    if let Some(p) = parent {
        args.extend(["-p".to_owned(), p.as_str().to_owned()]);
    }
    args.extend(["-m".to_owned(), text.to_owned()]);
    let inv = f.runner.repo(&f.repo).args(args);
    ObjectId::parse(inv.run().await.unwrap().stdout.trim_ascii_end()).unwrap()
}

#[tokio::test]
async fn update_cas_creates_moves_and_deletes_only_from_the_expected_value() {
    let f = fixture().await;
    let a = commit(&f, "a", None).await;
    let b = commit(&f, "b", Some(&a)).await;
    let main = RefName::branch(b"main").unwrap();

    // Create: must not exist yet.
    refs::update_cas(&f.runner, &f.repo, &main, Some(&a), None)
        .await
        .unwrap();
    assert_eq!(
        refs::read(&f.runner, &f.repo, &main).await.unwrap(),
        Some(a.clone())
    );
    match refs::update_cas(&f.runner, &f.repo, &main, Some(&b), None).await {
        Err(RefUpdateError::Conflict { current }) => assert_eq!(current, Some(a.clone())),
        other => panic!("{other:?}"),
    }
    // Move: from the expected value only.
    match refs::update_cas(&f.runner, &f.repo, &main, Some(&b), Some(&b)).await {
        Err(RefUpdateError::Conflict { current }) => assert_eq!(current, Some(a.clone())),
        other => panic!("{other:?}"),
    }
    refs::update_cas(&f.runner, &f.repo, &main, Some(&b), Some(&a))
        .await
        .unwrap();
    // Delete.
    assert!(matches!(
        refs::update_cas(&f.runner, &f.repo, &main, None, Some(&a)).await,
        Err(RefUpdateError::Conflict { .. })
    ));
    refs::update_cas(&f.runner, &f.repo, &main, None, Some(&b))
        .await
        .unwrap();
    assert_eq!(refs::read(&f.runner, &f.repo, &main).await.unwrap(), None);

    // `read` is exact: a longer name with the same prefix isn't the ref.
    let nested = RefName::parse(&b"refs/heads/main2"[..]).unwrap();
    refs::set(&f.runner, &f.repo, &nested, &a).await.unwrap();
    assert_eq!(refs::read(&f.runner, &f.repo, &main).await.unwrap(), None);
    refs::set(&f.runner, &f.repo, &nested, &b).await.unwrap();
    assert_eq!(
        refs::read(&f.runner, &f.repo, &nested).await.unwrap(),
        Some(b)
    );
}

#[tokio::test]
async fn pins_of_ci_runs_are_listed_and_removed_together() {
    let f = fixture().await;
    let one = commit(&f, "one", None).await;
    let two = commit(&f, "two", Some(&one)).await;
    assert_eq!(refs::ci_run_pins(&f.runner, &f.repo).await.unwrap(), []);
    let mut pins = vec![
        (RunId::new(), one.clone()),
        (RunId::new(), two.clone()),
        (RunId::new(), one.clone()),
    ];
    let other = refs::mr_head(1);
    for (name, oid) in pins
        .iter()
        .map(|(run, oid)| (refs::ci_run_pin(*run), oid))
        .chain([(other.clone(), &two)])
    {
        refs::update_cas(&f.runner, &f.repo, &name, Some(oid), None)
            .await
            .unwrap();
    }
    let mut found = refs::ci_run_pins(&f.runner, &f.repo).await.unwrap();
    found.sort_by_key(|(run, _)| *run);
    pins.sort_by_key(|(run, _)| *run);
    assert_eq!(found, pins);
    let kept = pins.pop().unwrap();
    refs::remove_ci_run_pins(&f.runner, &f.repo, &pins)
        .await
        .unwrap();
    let left = refs::ci_run_pins(&f.runner, &f.repo).await.unwrap();
    assert_eq!(left, [kept]);
    let head = refs::read(&f.runner, &f.repo, &other).await.unwrap();
    assert_eq!(head, Some(two));
}

#[tokio::test]
async fn conf_git_09_pinned_revisions_survive_force_push_and_gc() {
    let f = fixture().await;
    let mr = MergeRequestId::new();
    let branch = RefName::branch(b"topic").unwrap();
    let base = commit(&f, "base", None).await;
    let mut heads = Vec::new();
    let mut expected = None;
    // Three revisions, each a force push that drops the previous head.
    for (seq, text) in [(1, "one"), (2, "two"), (3, "three")] {
        let head = commit(&f, text, Some(&base)).await;
        refs::update_cas(&f.runner, &f.repo, &branch, Some(&head), expected.as_ref())
            .await
            .unwrap();
        refs::pin_revision(&f.runner, &f.repo, mr, seq, &head)
            .await
            .unwrap();
        // Pinning again is a no-op; pinning elsewhere is refused.
        refs::pin_revision(&f.runner, &f.repo, mr, seq, &head)
            .await
            .unwrap();
        assert!(
            refs::pin_revision(&f.runner, &f.repo, mr, seq, &base)
                .await
                .is_err()
        );
        refs::set(&f.runner, &f.repo, &refs::mr_head(7), &head)
            .await
            .unwrap();
        heads.push(head.clone());
        expected = Some(head);
    }
    f.runner
        .repo(&f.repo)
        .args(["reflog", "expire", "--expire=now", "--all"])
        .run()
        .await
        .unwrap();
    f.runner
        .repo(&f.repo)
        .args(["gc", "--prune=now", "--quiet"])
        .run()
        .await
        .unwrap();
    let mut reader = ObjectReader::open(&f.runner, &f.repo).await.unwrap();
    for head in &heads {
        reader.read_commit(head).await.unwrap();
    }
    assert_eq!(
        refs::read(&f.runner, &f.repo, &refs::mr_head(7))
            .await
            .unwrap(),
        heads.last().cloned()
    );

    // Removing the merge request's refs lets GC collect the old revisions.
    refs::remove_mr_refs(&f.runner, &f.repo, mr, 7)
        .await
        .unwrap();
    assert_eq!(
        refs::read(&f.runner, &f.repo, &refs::mr_head(7))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        refs::read(&f.runner, &f.repo, &refs::mr_revision_pin(mr, 1))
            .await
            .unwrap(),
        None
    );
    f.runner
        .repo(&f.repo)
        .args(["gc", "--prune=now", "--quiet"])
        .run()
        .await
        .unwrap();
    assert!(
        !refs::commit_exists(&f.runner, &f.repo, &heads[0])
            .await
            .unwrap()
    );
    assert!(
        refs::commit_exists(&f.runner, &f.repo, &heads[2])
            .await
            .unwrap()
    );
}

/// Copies every file under `from` to the same place under `to`.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

/// Refs listed from one repository are written into new repositories of
/// both ref formats in one transaction: all of them, or none when one
/// points to an object that isn't there.
#[tokio::test]
async fn list_all_and_create_all_carry_refs_into_both_ref_formats() {
    use slath_git::storage::{self, RefFormat};
    let f = fixture().await;
    let one = commit(&f, "one", None).await;
    let two = commit(&f, "two", Some(&one)).await;
    for (name, oid) in [
        ("refs/heads/main", &two),
        ("refs/heads/topic", &one),
        ("refs/slath/test/pin", &one),
    ] {
        refs::update_cas(
            &f.runner,
            &f.repo,
            &RefName::parse(name).unwrap(),
            Some(oid),
            None,
        )
        .await
        .unwrap();
    }
    let listed = refs::list_all(&f.runner, &f.repo).await.unwrap();
    let names: Vec<&[u8]> = listed.iter().map(|(n, _)| n.as_bytes()).collect();
    assert_eq!(
        names,
        [
            b"refs/heads/main".as_slice(),
            b"refs/heads/topic",
            b"refs/slath/test/pin"
        ]
    );
    let data = f._dir.path().join("data");
    for format in [RefFormat::Files, RefFormat::Reftable] {
        let repo = storage::create_bare_with(
            &f.runner,
            &data,
            slath_core::ids::RepoId::new(),
            "main",
            format,
        )
        .await
        .unwrap();
        assert_eq!(storage::ref_format(&f.runner, &repo).await.unwrap(), format);
        copy_tree(&f.repo.join("objects"), &repo.join("objects"));
        let mut broken = listed.clone();
        broken.push((
            RefName::parse("refs/heads/gone").unwrap(),
            ObjectId::parse("1234567890123456789012345678901234567890").unwrap(),
        ));
        assert!(refs::create_all(&f.runner, &repo, &broken).await.is_err());
        assert!(
            refs::list_all(&f.runner, &repo).await.unwrap().is_empty(),
            "{format:?}: a failed transaction wrote refs"
        );
        refs::create_all(&f.runner, &repo, &listed).await.unwrap();
        assert_eq!(
            refs::list_all(&f.runner, &repo).await.unwrap(),
            listed,
            "{format:?}"
        );
    }
}

#[tokio::test]
async fn an_id_means_its_commit_whatever_refs_are_called_like_it() {
    let f = fixture().await;
    let wanted = commit(&f, "wanted", None).await;
    let other = commit(&f, "other", None).await;
    let set = async |name: String| {
        let name = RefName::parse(name).unwrap();
        refs::set(&f.runner, &f.repo, &name, &other).await.unwrap();
    };
    let short = &wanted.as_str()[..10];
    set(format!("refs/heads/{wanted}/file.txt")).await;
    set(format!("refs/tags/{wanted}")).await;
    set(format!("refs/heads/{short}")).await;

    for text in [format!("{wanted}"), format!("{wanted}/file.txt")] {
        let found = resolve_ref_path(&f.runner, &f.repo, text.as_bytes()).await;
        let found = found.unwrap().unwrap();
        assert_eq!(
            (found.kind, found.commit),
            (RefKind::Commit, wanted.clone())
        );
    }
    // A short one isn't looked up as an ID there, so it's the branch.
    let found = resolve_ref_path(&f.runner, &f.repo, short.as_bytes()).await;
    assert_eq!(found.unwrap().unwrap().commit, other);

    // Where a text mentions a commit, it's never the branch.
    let mentioned = async |id: &str| {
        let found = resolve_commit_prefix(&f.runner, &f.repo, id).await;
        found.unwrap()
    };
    let full = Some(wanted.as_str().to_owned());
    assert_eq!(mentioned(short).await, full);
    assert_eq!(mentioned(&short.to_uppercase()).await, full);
    assert_eq!(mentioned(wanted.as_str()).await, full);
    assert_eq!(mentioned("0000000").await, None);
    let blob = f.runner.repo(&f.repo).args(["rev-parse"]);
    let blob = blob.arg(format!("{wanted}:file.txt")).run().await.unwrap();
    let blob = std::str::from_utf8(blob.stdout.trim_ascii_end()).unwrap();
    assert_eq!(mentioned(&blob[..12]).await, None, "a file isn't a commit");
}

#[tokio::test]
async fn a_short_id_that_two_commits_share_names_neither() {
    let f = fixture().await;
    // With these times, the IDs are the same in every run.
    let mut stream = String::new();
    for n in 0..1000 {
        stream.push_str(&format!(
            "commit refs/heads/main\ncommitter T <t@example.org> {n} +0000\ndata 0\n\n"
        ));
    }
    let import = f.runner.repo(&f.repo).args(["fast-import", "--quiet"]);
    import.stdin(stream.into_bytes()).run().await.unwrap();
    let all = f.runner.repo(&f.repo).args(["rev-list", "main"]);
    let all = String::from_utf8(all.run().await.unwrap().stdout).unwrap();
    let mut ids: Vec<&str> = all.lines().collect();
    ids.sort_unstable();
    let pair = ids.windows(2).find(|w| w[0][..4] == w[1][..4]).unwrap();
    let mentioned = async |id: &str| {
        let found = resolve_commit_prefix(&f.runner, &f.repo, id).await;
        found.unwrap()
    };
    assert_eq!(mentioned(&pair[0][..4]).await, None);
    assert_eq!(mentioned(&pair[0][..16]).await.as_deref(), Some(pair[0]));
}

#[tokio::test]
async fn a_link_finds_the_longest_branch_then_a_tag() {
    let f = fixture().await;
    let (branch, tag) = (commit(&f, "b", None).await, commit(&f, "t", None).await);
    let set = async |name: &str, to: &ObjectId| {
        let name = RefName::parse(name.as_bytes()).unwrap();
        refs::set(&f.runner, &f.repo, &name, to).await.unwrap();
    };
    set("refs/heads/team/a", &branch).await;
    set("refs/heads/-x", &branch).await;
    set("refs/heads/both", &branch).await;
    set("refs/tags/both", &tag).await;
    set("refs/tags/team", &tag).await;
    set("refs/tags/v1", &tag).await;
    let look = async |text: &str| {
        let found = resolve_ref_path(&f.runner, &f.repo, text.as_bytes()).await;
        found.unwrap().map(|r| {
            let name = String::from_utf8(r.name).unwrap();
            let path = String::from_utf8_lossy(r.path.as_bytes()).into_owned();
            (r.kind, name, path, r.commit)
        })
    };
    for (text, kind, name, path) in [
        ("team/a", RefKind::Branch, "team/a", ""),
        ("team/a/src/x.rs", RefKind::Branch, "team/a", "src/x.rs"),
        ("team/b", RefKind::Tag, "team", "b"),
        ("both/x", RefKind::Branch, "both", "x"),
        ("v1", RefKind::Tag, "v1", ""),
        ("-x/a [1]*.txt", RefKind::Branch, "-x", "a [1]*.txt"),
    ] {
        let commit = if kind == RefKind::Tag { &tag } else { &branch };
        let expected = (kind, name.to_owned(), path.to_owned(), commit.clone());
        assert_eq!(look(text).await, Some(expected), "{text}");
    }
    let long = format!("v1/{}", "a/".repeat(2000) + "b");
    assert_eq!(look(&long).await.unwrap().1, "v1");
    // Patterns, revisions, full names, and parts of names find nothing.
    for text in [
        "te",
        "team*",
        "*",
        "v1^{}",
        "v1~0",
        "refs/tags/v1",
        "..",
        " ",
    ] {
        assert_eq!(look(text).await, None, "{text}");
    }
}

#[tokio::test]
async fn a_ref_that_somebody_else_writes_is_waited_for() {
    let f = fixture().await;
    let (one, two) = (commit(&f, "1", None).await, commit(&f, "2", None).await);
    let name = RefName::parse("refs/slath/mr/a/r1").unwrap();
    let lock = f.repo.join("refs/slath/mr/a/r1.lock");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();
    let other = std::thread::spawn({
        let (lock, to) = (lock.clone(), f.repo.join("refs/slath/mr/a/r1"));
        let line = format!("{}\n", one.as_str());
        move || {
            std::thread::sleep(Duration::from_millis(600));
            std::fs::write(&lock, line).unwrap();
            std::fs::rename(lock, to).unwrap();
        }
    });
    // It finds what the other one has written, instead of failing.
    let result = refs::update_cas(&f.runner, &f.repo, &name, Some(&two), None).await;
    other.join().unwrap();
    assert!(
        matches!(&result, Err(RefUpdateError::Conflict { current: Some(c) }) if *c == one),
        "{result:?}"
    );
}
