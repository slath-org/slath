// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Searching the files of a commit. Needs a system Git at `/usr/bin/git`
//! (or `$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use slath_git::args::RepoPath;
use slath_git::code_search::{Found, InFile, Limits, Line, Question, Scope, Stop, search};
use slath_git::{ObjectId, Runner, RunnerConfig};

const LIMITS: Limits = Limits {
    time: Duration::from_secs(20),
    bytes: 1 << 30,
    file_bytes: 1 << 20,
    lines: 100_000,
    lines_per_file: 1000,
    context: 0,
};

fn git_bin() -> PathBuf {
    std::env::var_os("SLATH_TEST_GIT").map_or_else(|| "/usr/bin/git".into(), PathBuf::from)
}

struct Repo {
    dir: tempfile::TempDir,
    runner: Runner,
}

impl Repo {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let runner = Runner::new(RunnerConfig::new(git_bin(), home)).unwrap();
        let repo = Self { dir, runner };
        repo.git(&["init", "-q", "-b", "main"]);
        for (path, text) in files {
            let path = repo.dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        repo.commit();
        repo
    }

    fn commit(&self) {
        self.git(&["add", "-A", "--", ".", ":!home"]);
        self.git(&["commit", "-q", "-m", "files"]);
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new(git_bin())
            .current_dir(self.dir.path())
            .args(["-c", "user.name=T", "-c", "user.email=t@example.org"])
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        // `git grep` that finds nothing ends with 1 and says nothing.
        assert!(
            out.status.success() || error.is_empty(),
            "{args:?}: {error}"
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn scope(&self) -> Scope {
        let head = self.git(&["rev-parse", "HEAD"]);
        Scope {
            commit: ObjectId::parse(head.trim().as_bytes()).unwrap(),
            below: RepoPath::parse("").unwrap(),
            keep: Arc::new(|_| true),
        }
    }

    async fn search(&self, scope: &Scope, question: &Question, limits: &Limits) -> Found {
        let git_dir = self.dir.path().join(".git");
        let pattern = question.compile().unwrap();
        let found = search(&self.runner, &git_dir, scope, &pattern, limits, ());
        found.await.unwrap()
    }
}

fn words(text: &str) -> Question {
    Question {
        text: text.to_owned(),
        ..Question::default()
    }
}

/// The lines as `git grep -n` prints them.
fn printed(found: &Found) -> Vec<String> {
    let of_file = |file: &InFile| {
        let path = String::from_utf8(file.path.clone()).unwrap();
        let text = |line: &Line| {
            let pieces = line.pieces.iter().map(|piece| piece.text.as_str());
            format!("{path}:{}:{}", line.number, pieces.collect::<String>())
        };
        file.lines.iter().map(text).collect::<Vec<_>>()
    };
    found.files.iter().flat_map(of_file).collect()
}

fn paths(found: &Found) -> Vec<&str> {
    let files = found.files.iter();
    files
        .map(|f| std::str::from_utf8(&f.path).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn conf_git_14_finds_what_git_grep_finds() {
    let mut late = vec![b'x'; 9000];
    late.extend_from_slice(b"\n\0 needle after a zero byte\n");
    let many: Vec<(String, String)> = (0..300)
        .map(|i| {
            let text = format!("fn a{i}() {{\n    needle({i});\n}}\n").repeat(1 + i % 7);
            (format!("src/{:02}/{i}.rs", i % 13), text)
        })
        .collect();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("binary.bin", b"\0needle\n"),
        ("late.txt", &late),
        ("empty", b""),
        ("no-end", b"needle"),
        ("windows.txt", b"a\r\nNeedle (x)\r\n"),
        ("sp ace/\u{e4}.md", "Eine needle für Ünal\n".as_bytes()),
        ("latin.txt", b"needle \xe4\n"),
    ];
    files.extend(many.iter().map(|(p, t)| (p.as_str(), t.as_bytes())));
    let repo = Repo::new(&files);
    std::os::unix::fs::symlink("needle", repo.dir.path().join("link")).unwrap();
    repo.commit();
    let scope = repo.scope();
    let grep = |args: &[&str]| {
        let mut all = vec!["-c", "core.quotePath=false", "grep", "-nI"];
        all.extend(args);
        all.push(scope.commit.as_str());
        let out = repo.git(&all);
        let start = format!("{}:", scope.commit);
        let lines = out.lines().map(|line| line.strip_prefix(&start).unwrap());
        lines
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>()
    };

    let found = repo.search(&scope, &words("needle"), &LIMITS).await;
    let expected = grep(&["-i", "-F", "-e", "needle"]);
    assert!(expected.len() > 300, "{}", expected.len());
    assert_eq!(printed(&found), expected);
    assert_eq!((found.lines, found.stopped), (expected.len(), None));
    assert_eq!((found.binary, found.too_large), (1, 0));
    assert_eq!(found.all, Some(found.searched + found.binary));

    let expression = Question {
        is_regex: true,
        ..words(r"^\s+needle\((1|2)[0-9]\);$")
    };
    let found = repo.search(&scope, &expression, &LIMITS).await;
    let expected = grep(&["-E", "-e", r"^\s+needle\((1|2)[0-9]\);$"]);
    assert!(!expected.is_empty());
    assert_eq!(printed(&found), expected);

    let nothing = repo.search(&scope, &words("nowhere"), &LIMITS).await;
    assert_eq!((nothing.lines, nothing.stopped), (0, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn conf_git_14_only_the_wanted_paths_are_searched() {
    let repo = Repo::new(&[
        ("a/x.rs", b"needle\n"),
        ("a/deep/y.rs", b"needle\n"),
        ("ab/z.rs", b"needle\n"),
        (":(glob)**/w.rs", b"needle\n"),
        ("w.rs", b"needle\n"),
    ]);
    let below = |path: &str| Scope {
        below: RepoPath::parse(path).unwrap(),
        ..repo.scope()
    };
    let question = words("needle");
    let found = repo.search(&below("a"), &question, &LIMITS).await;
    assert_eq!(paths(&found), ["a/deep/y.rs", "a/x.rs"]);
    let found = repo.search(&below("a/x.rs"), &question, &LIMITS).await;
    assert_eq!(paths(&found), ["a/x.rs"]);
    // The name of a directory is never a pattern.
    let found = repo.search(&below(":(glob)**"), &question, &LIMITS).await;
    assert_eq!(paths(&found), [":(glob)**/w.rs"]);
    let found = repo.search(&below("nowhere"), &question, &LIMITS).await;
    assert_eq!((found.files.len(), found.all), (0, Some(0)));

    let scope = Scope {
        keep: Arc::new(|path| path.starts_with(b"ab/")),
        ..repo.scope()
    };
    let found = repo.search(&scope, &question, &LIMITS).await;
    assert_eq!((paths(&found), found.all), (vec!["ab/z.rs"], Some(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn conf_git_14_a_search_stops_at_its_limits_and_says_so() {
    let text = "needle\n".repeat(20);
    let files: Vec<String> = (0..50).map(|i| format!("{i:02}.txt")).collect();
    let files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|f| (f.as_str(), text.as_bytes()))
        .collect();
    let repo = Repo::new(&files);
    let (scope, question) = (repo.scope(), words("needle"));

    let limits = Limits {
        lines: 45,
        lines_per_file: 10,
        ..LIMITS
    };
    let found = repo.search(&scope, &question, &limits).await;
    assert_eq!((found.lines, found.stopped), (45, Some(Stop::Lines)));
    let kept: Vec<_> = found
        .files
        .iter()
        .map(|f| (f.lines.len(), f.more))
        .collect();
    assert_eq!(kept, [(10, 10), (10, 10), (10, 10), (10, 10), (5, 15)]);
    assert_eq!(found.all, Some(50));

    let limits = Limits {
        bytes: 3 * text.len() as u64,
        ..LIMITS
    };
    let found = repo.search(&scope, &question, &limits).await;
    assert_eq!((found.searched, found.stopped), (3, Some(Stop::Bytes)));
    assert_eq!((found.files.len(), found.all), (3, Some(50)));

    let limits = Limits {
        file_bytes: text.len() as u64 - 1,
        ..LIMITS
    };
    let found = repo.search(&scope, &question, &limits).await;
    assert_eq!((found.too_large, found.all), (50, Some(0)));

    let limits = Limits {
        time: Duration::ZERO,
        ..LIMITS
    };
    let found = repo.search(&scope, &question, &limits).await;
    assert_eq!(found.stopped, Some(Stop::Time));
}

#[tokio::test(flavor = "multi_thread")]
async fn conf_git_14_a_dropped_search_leaves_nothing_behind() {
    // The first file takes minutes with this expression, since nothing in it
    // repeats. The others are so many that the list waits for them.
    let mut dice = 1_u64;
    let mut slow: String = (0..1_000_000)
        .map(|_| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            if dice & 1 == 0 { 'a' } else { 'b' }
        })
        .collect();
    for i in (0..60).rev() {
        slow.insert(i * 16_000, '\n');
    }
    let names: Vec<String> = (0..4000).map(|i| format!("{i:04}.txt")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), if i == 0 { slow.as_bytes() } else { b"x" }))
        .collect();
    let repo = Repo::new(&files);
    let mut config = RunnerConfig::new(git_bin(), repo.dir.path().join("home"));
    config.max_concurrent = 1;
    let runner = Runner::new(config).unwrap();
    let question = Question {
        text: "(a|b)*a(a|b){3000}c".to_owned(),
        is_regex: true,
        ..Question::default()
    };
    let (git_dir, scope) = (repo.dir.path().join(".git"), repo.scope());
    let pattern = question.compile().unwrap();
    let turn = Arc::new(());
    let taken = Arc::clone(&turn);
    let search = search(&runner, &git_dir, &scope, &pattern, &LIMITS, taken);
    let ended = tokio::time::timeout(Duration::from_secs(2), search).await;
    assert!(ended.is_err(), "the expression is too fast for this test");

    // Its process is gone, so the next one gets the only place.
    let next = runner.repo(&git_dir).args(["rev-parse", "HEAD"]).run();
    let next = tokio::time::timeout(Duration::from_secs(10), next).await;
    assert!(next.expect("Git's place is taken").is_ok());
    // The thread keeps the turn, but not for long.
    let released = async {
        while Arc::strong_count(&turn) > 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let released = tokio::time::timeout(Duration::from_secs(20), released).await;
    assert!(released.is_ok(), "a thread goes on");
}
