// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Diff helpers against a real Git (`/usr/bin/git` or `$SLATH_TEST_GIT`):
//! ignoring whitespace, generated-file attributes, range-diff, the stack
//! reader for change identity, and which versions were only rebased.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::Duration;

use slath_git::browse::{self, DiffOptions};
use slath_git::changes::{Placed, only_rebased};
use slath_git::{ObjectId, Runner, RunnerConfig};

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

async fn oid(f: &Fixture, args: &[&str], stdin: Vec<u8>) -> ObjectId {
    let out = f
        .runner
        .repo(&f.repo)
        .args(args)
        .stdin(stdin)
        .run()
        .await
        .unwrap();
    ObjectId::parse(out.stdout.trim_ascii_end()).unwrap()
}

/// A commit with exactly these files on top of `parent`.
async fn commit(
    f: &Fixture,
    files: &[(&str, &str)],
    msg: &str,
    parent: Option<&ObjectId>,
) -> ObjectId {
    let mut tree = String::new();
    let mut sorted = files.to_vec();
    sorted.sort_unstable();
    for (name, text) in sorted {
        let blob = oid(
            f,
            &["hash-object", "-w", "--stdin"],
            text.as_bytes().to_vec(),
        )
        .await;
        tree.push_str(&format!("100644 blob {}\t{name}\n", blob.as_str()));
    }
    let tree = oid(f, &["mktree"], tree.into_bytes()).await;
    let mut args = vec![
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@example.org",
        "commit-tree",
        tree.as_str(),
        "-m",
        msg,
    ];
    if let Some(p) = parent {
        args.extend(["-p", p.as_str()]);
    }
    oid(f, &args, Vec::new()).await
}

#[tokio::test]
async fn subjects_of_missing_commits_are_left_out() {
    let f = fixture().await;
    let one = commit(&f, &[("a", "1")], "First\n\nMore", None).await;
    let two = commit(&f, &[("a", "2")], "Second", Some(&one)).await;
    let missing = "1".repeat(one.as_str().len());
    let read = async |commits: &[&str]| {
        let commits = commits.iter().copied();
        let found = browse::subjects(&f.runner, &f.repo, commits, Duration::from_secs(20)).await;
        let found = found.unwrap().into_iter();
        let mut found: Vec<_> = found
            .map(|(commit, (_, subject))| (subject, commit))
            .collect();
        found.sort();
        found
    };
    let both = [
        ("First".to_owned(), one.as_str().to_owned()),
        ("Second".to_owned(), two.as_str().to_owned()),
    ];
    let asked = [two.as_str(), &missing, one.as_str(), two.as_str()];
    assert_eq!(read(&asked).await, both);
    assert_eq!(read(&[&missing]).await, []);
    assert_eq!(read(&[]).await, []);
}

#[tokio::test]
async fn ignoring_whitespace() {
    let f = fixture().await;
    let a = commit(&f, &[("x", "a\nb\n")], "a", None).await;
    let b = commit(&f, &[("x", "  a\n  b\n")], "b", Some(&a)).await;
    let (plain, _) = browse::diff(
        &f.runner,
        &f.repo,
        Some(&a),
        &b,
        DiffOptions::default(),
        1 << 20,
    )
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&plain).contains("+  a"));
    let (ws, _) = browse::diff(
        &f.runner,
        &f.repo,
        Some(&a),
        &b,
        DiffOptions {
            ignore_whitespace: true,
        },
        1 << 20,
    )
    .await
    .unwrap();
    assert!(!String::from_utf8_lossy(&ws).contains("+  a"));
}

#[tokio::test]
async fn generated_files_from_the_commits_attributes() {
    let f = fixture().await;
    let c = commit(
        &f,
        &[
            (".gitattributes", "gen/* linguist-generated\nlock.json slath-generated\nkeep.txt -linguist-generated\n"),
            ("lock.json", "{}"),
            ("keep.txt", "k"),
            ("src.rs", "s"),
        ],
        "c",
        None,
    )
    .await;
    let paths: Vec<Vec<u8>> = ["gen/out.js", "lock.json", "keep.txt", "src.rs"]
        .iter()
        .map(|p| p.as_bytes().to_vec())
        .collect();
    let mut got: Vec<String> = browse::generated_paths(&f.runner, &f.repo, &c, &paths)
        .await
        .unwrap()
        .into_iter()
        .map(|p| String::from_utf8(p).unwrap())
        .collect();
    got.sort();
    assert_eq!(got, vec!["gen/out.js", "lock.json"]);
}

#[tokio::test]
async fn range_diff_pairs_rewritten_commits() {
    let f = fixture().await;
    let base = commit(&f, &[("x", "base\n")], "base", None).await;
    let lines = |edit: bool| -> String {
        (0..10)
            .map(|i| {
                if edit && i == 4 {
                    "one, fixed\n".to_owned()
                } else {
                    format!("line {i}\n")
                }
            })
            .collect()
    };
    let (y1, y2) = (lines(false), lines(true));
    let one = commit(&f, &[("x", "base\n"), ("y", &y1)], "Add y", Some(&base)).await;
    let rewritten = commit(&f, &[("x", "base\n"), ("y", &y2)], "Add y", Some(&base)).await;
    let (out, cut) = browse::range_diff(
        &f.runner,
        &f.repo,
        (&base, &one),
        (&base, &rewritten),
        60,
        1 << 20,
    )
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&out);
    assert!(!cut);
    assert!(text.contains("1:") && text.contains(" ! 1:"), "{text}");
    assert!(text.contains("one, fixed"), "{text}");
}

#[tokio::test]
async fn stack_reads_ids_patches_and_conflicts() {
    let f = fixture().await;
    let base = commit(&f, &[("x", "base\n")], "base", None).await;
    let c = commit(
        &f,
        &[("x", "base\n"), ("y", "y\n")],
        "Add y\n\nChange-Id: I0123456789abcdef0123456789abcdef01234567",
        Some(&base),
    )
    .await;
    let conflict = commit(
        &f,
        &[
            ("x", "base\n"),
            (".jjconflict-base-0", "b"),
            (".jjconflict-side-0", "s"),
        ],
        "conflicted",
        Some(&c),
    )
    .await;
    let s = slath_git::changes::stack(&f.runner, &f.repo, &[c.clone(), conflict.clone()], 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        s[0].trailer.as_deref(),
        Some("I0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(s[0].parent.as_ref(), Some(&base));
    assert!(s[0].patch_id.as_deref().is_some_and(|p| p.len() == 40));
    assert!(String::from_utf8_lossy(&s[0].patch).contains("+y"));
    assert!(!s[0].conflicted);
    assert!(s[1].conflicted);
    // Without patches: IDs only.
    let s = slath_git::changes::stack(&f.runner, &f.repo, &[c], 0)
        .await
        .unwrap();
    assert!(s[0].patch.is_empty() && s[0].patch_id.is_none());
}

/// Two functions with the same lines, each with or without `grant(u)`.
fn twins(public: &str, internal: &str) -> String {
    let f = |name: &str, extra: &str| {
        format!(
            "def {name}(u):\n    check(u)\n    a()\n    b()\n{extra}    c()\n    d()\n    return\n\n\n\n"
        )
    };
    f("public", public) + &f("internal", internal)
}

#[tokio::test]
async fn only_rebased_versions_are_the_same_change_on_another_parent() {
    const G: &str = "    grant(u)\n";
    let f = fixture().await;
    let base = commit(&f, &[("auth.py", &twins("", ""))], "base", None).await;
    let old = commit(&f, &[("auth.py", &twins("", G))], "x", Some(&base)).await;
    let header = |s: String| format!("# A header\n\n{s}");
    // The target moved on, in the same file.
    let moved = header(twins("", ""));
    let target = commit(&f, &[("auth.py", &moved)], "up", Some(&base)).await;
    // The target changed the lines next to the change.
    let near = twins("", "").replace("    b()\n", "    b2()\n");
    let conflicting = commit(&f, &[("auth.py", &near)], "near", Some(&base)).await;

    let indented = twins("", "  grant(u)\n");
    let spaced = twins("", "    grant( u )\n");
    let elsewhere = twins(G, "");
    let rebased = header(twins("", G));
    let rebased_indented = header(indented.clone());
    let rebased_elsewhere = header(elsewhere.clone());
    let resolved = near.replacen("    b2()\n    c()", "    b2()\n    grant(u)\n    c()", 2);
    let cases: [(&str, &str, &ObjectId, bool); 8] = [
        ("indentation", &indented, &base, false),
        ("spaces inside a line", &spaced, &base, false),
        ("another function", &elsewhere, &base, false),
        ("a rebase", &rebased, &target, true),
        (
            "a rebase with indentation",
            &rebased_indented,
            &target,
            false,
        ),
        (
            "a rebase to another function",
            &rebased_elsewhere,
            &target,
            false,
        ),
        ("a rebase with a conflict", &resolved, &conflicting, false),
        ("a new message", &twins("", G), &base, true),
    ];
    let mut oids = vec![old.clone()];
    for (name, text, parent, _) in &cases {
        oids.push(commit(&f, &[("auth.py", text)], name, Some(parent)).await);
    }
    let stack = slath_git::changes::stack(&f.runner, &f.repo, &oids, 1 << 20)
        .await
        .unwrap();
    let placed: Vec<Placed> = stack
        .iter()
        .map(|c| Placed {
            commit: c.oid.clone(),
            parent: c.parent.clone(),
            patch_id: c.patch_id.clone(),
        })
        .collect();
    // The patch ID tells none of the first three apart from the original.
    for i in 1..=3 {
        assert_eq!(placed[i].patch_id, placed[0].patch_id, "{}", cases[i - 1].0);
    }
    let pairs: Vec<(Placed, Placed)> = placed[1..]
        .iter()
        .map(|p| (placed[0].clone(), p.clone()))
        .collect();
    let got = only_rebased(&f.runner, &f.repo, &pairs).await.unwrap();
    for ((name, _, _, want), got) in cases.iter().zip(&got) {
        assert_eq!(got, want, "{name}");
    }
    // The same commit again; no patch ID; one side without a parent.
    let same = (placed[0].clone(), placed[0].clone());
    let unread = Placed {
        patch_id: None,
        ..placed[4].clone()
    };
    let root = Placed {
        parent: None,
        ..placed[4].clone()
    };
    let got = only_rebased(
        &f.runner,
        &f.repo,
        &[
            same,
            (placed[0].clone(), unread.clone()),
            (unread, placed[4].clone()),
            (placed[0].clone(), root),
        ],
    )
    .await
    .unwrap();
    assert_eq!(got, [true, false, false, false]);
    // A missing object is an error, not an answer.
    let gone = Placed {
        parent: Some(ObjectId::parse(b"1111111111111111111111111111111111111111").unwrap()),
        ..placed[4].clone()
    };
    assert!(
        only_rebased(&f.runner, &f.repo, &[(placed[0].clone(), gone)])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn commit_stats_in_the_order_asked() {
    let f = fixture().await;
    let a = commit(&f, &[("x", "a\nb\n")], "a", None).await;
    let b = commit(&f, &[("x", "a\nc\n"), ("y", "1\n2\n3\n")], "b", Some(&a)).await;
    let empty = commit(&f, &[("x", "a\nc\n"), ("y", "1\n2\n3\n")], "e", Some(&b)).await;
    let stats = browse::commit_stats(&f.runner, &f.repo, &[b.clone(), empty.clone(), a.clone()])
        .await
        .unwrap();
    let got: Vec<(ObjectId, usize, usize, usize)> = stats
        .iter()
        .map(|s| (s.oid.clone(), s.files, s.added, s.removed))
        .collect();
    assert_eq!(got, vec![(b, 2, 4, 1), (empty, 0, 0, 0), (a, 1, 2, 0)]);
    assert!(
        stats
            .iter()
            .all(|s| s.author_name == "T" && s.author_time > 0)
    );
    assert!(
        browse::commit_stats(&f.runner, &f.repo, &[])
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_head_commit_has_its_whole_message() {
    let f = fixture().await;
    let text = format!("Add x\n\n{}\n[skip ci]", "It was missing. ".repeat(200));
    let long = "\u{fc}".repeat(50 * 1024);
    for (message, expected) in [(&*text, &*text), (&*long, &long[..64 * 1024])] {
        let oid = commit(&f, &[("x", "a\n")], message, None).await;
        let head = browse::head_commit(&f.runner, &f.repo, &oid).await.unwrap();
        let head = head.unwrap();
        assert!(head.message == expected, "{}", head.message.len());
        assert_eq!(head.author_name, "T");
        assert!(head.committed_at.contains('T'), "{}", head.committed_at);
    }
}
