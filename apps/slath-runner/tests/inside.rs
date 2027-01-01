// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The helper runs programs, tells what they print, and leaves nothing
//! running.
#![allow(clippy::unwrap_used)]

#[path = "common/built.rs"]
mod built;

use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use slath_runner_lib::wire::{Bytes, Order, Said, receive, send};

struct Helper {
    process: Child,
    orders: Option<ChildStdin>,
    answers: BufReader<ChildStdout>,
}

impl Helper {
    fn start() -> Self {
        let mut command = Command::new(built::runner_bin());
        command.arg("inside").env("OF_HELPER", "1");
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = command.spawn().unwrap();
        let mut helper = Self {
            orders: process.stdin.take(),
            answers: BufReader::new(process.stdout.take().unwrap()),
            process,
        };
        let Said::Ready { env } = helper.answer() else {
            panic!("not ready")
        };
        assert!(env.contains(&("OF_HELPER".to_owned(), "1".to_owned())));
        helper
    }

    fn send(&mut self, order: &Order) {
        send(self.orders.as_mut().unwrap(), order).unwrap();
    }

    fn answer(&mut self) -> Said {
        receive(&mut self.answers).unwrap().unwrap()
    }

    /// The content of a file, and whether that's all of it.
    fn file(&mut self) -> (Vec<u8>, bool) {
        let Said::File { size, is_whole } = self.answer() else {
            panic!("not a file")
        };
        let mut content = vec![0; size];
        self.answers.read_exact(&mut content).unwrap();
        (content, is_whole)
    }

    fn shell(&mut self, id: u32, script: &str) {
        self.send(&Order::Run {
            id,
            program: "/bin/sh".to_owned(),
            arguments: vec!["-c".to_owned(), script.to_owned()],
            env: vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
            directory: "/".to_owned(),
        });
    }

    /// What a program prints, and its code and signal.
    fn end_of(&mut self, id: u32) -> (Vec<String>, Option<i32>, Option<i32>) {
        let mut lines = Vec::new();
        loop {
            match self.answer() {
                Said::Printed { id: of, line } if of == id => lines.push(line),
                Said::Ended {
                    id: of,
                    code,
                    signal,
                } if of == id => return (lines, code, signal),
                other => panic!("{other:?}"),
            }
        }
    }

    fn run(&mut self, script: &str) -> (Vec<String>, Option<i32>) {
        self.shell(1, script);
        let (lines, code, _) = self.end_of(1);
        (lines, code)
    }

    /// Waits until the helper has gone by itself.
    fn wait(&mut self) {
        assert!(self.process.wait().unwrap().success());
    }
}

/// Whether a process still runs. What the helper leaves behind when it goes
/// isn't its child anymore, so somebody else has to let go of it.
fn runs(id: &str) -> bool {
    let ps = Command::new("ps").args(["-o", "stat=", "-p", id]).output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    !state.trim().is_empty() && !state.starts_with('Z')
}

#[test]
fn conf_ci_10_a_program_runs_with_its_variables_only() {
    let mut helper = Helper::start();
    let (lines, code) =
        helper.run("env | grep -v ^_= | grep -v ^SHLVL= | cut -d= -f1 | sort; pwd; exit 3");
    // The mark by which the helper finds its processes, where it needs one.
    let lines: Vec<_> = lines
        .into_iter()
        .filter(|l| l != "SLATH_JOB_PROCESS")
        .collect();
    assert_eq!(
        (lines, code),
        (vec!["PATH".into(), "PWD".into(), "/".into()], Some(3))
    );
    // Nothing waits for input that never comes.
    assert_eq!(helper.run("cat").1, Some(0));
    helper.send(&Order::Run {
        id: 7,
        program: "/no/such/program".to_owned(),
        arguments: Vec::new(),
        env: Vec::new(),
        directory: "/".to_owned(),
    });
    assert!(matches!(helper.answer(), Said::NotStarted { id: 7, .. }));
}

#[test]
fn conf_ci_04_all_output_comes_in_its_order() {
    let mut helper = Helper::start();
    let script = "for i in 1 2 3; do echo out $i; echo err $i >&2; done; printf 'a\\r\\nb\\377'";
    let (lines, _) = helper.run(script);
    let expected = [
        "out 1",
        "err 1",
        "out 2",
        "err 2",
        "out 3",
        "err 3",
        "a",
        "b\u{fffd}",
    ];
    assert_eq!(lines, expected);
    let (lines, _) = helper.run("seq 100000");
    assert_eq!(
        (lines.len(), lines.last().unwrap().as_str()),
        (100_000, "100000")
    );
    let (lines, _) = helper.run("head -c 1500000 /dev/zero | tr '\\0' x");
    let lengths: Vec<_> = lines.iter().map(String::len).collect();
    assert_eq!(lengths, [1024 * 1024, 1_500_000 - 1024 * 1024]);
}

#[test]
fn conf_ci_10_what_runs_in_the_background_holds_up_nothing() {
    let mut helper = Helper::start();
    let start = Instant::now();
    let (lines, code) = helper.run("(sleep 1; echo late; sleep 60) & echo $!");
    assert_eq!(code, Some(0));
    assert!(start.elapsed() < Duration::from_millis(900));
    // Its output still comes, and it runs on while other steps do.
    assert!(matches!(helper.answer(), Said::Printed { line, .. } if line == "late"));
    assert_eq!(helper.run("echo next").0, ["next"]);
    assert!(runs(&lines[0]));
    helper.send(&Order::End);
    helper.wait();
    assert!(!runs(&lines[0]));
}

/// A step can stop a server of an earlier step and wait until it's gone.
#[test]
fn conf_ci_10_what_ends_in_the_background_is_gone_for_the_steps_too() {
    let mut helper = Helper::start();
    let (server, _) = helper.run("sleep 60 >/dev/null 2>&1 & echo $!");
    let script = format!(
        "kill {0}; for i in $(seq 50); do kill -0 {0} 2>/dev/null || exec echo gone; \
         sleep 0.1; done; echo still there",
        server[0]
    );
    assert_eq!(helper.run(&script).0, ["gone"]);
}

#[test]
fn conf_ci_01_a_program_is_asked_to_stop_and_then_killed() {
    let mut helper = Helper::start();
    let stop = |id| Order::Stop { id, grace_ms: 300 };
    helper.shell(
        1,
        "trap 'echo bye; exit 5' TERM; echo on; while :; do sleep 0.05; done",
    );
    assert!(matches!(helper.answer(), Said::Printed { .. }));
    helper.send(&stop(1));
    let (lines, code, _) = helper.end_of(1);
    assert_eq!((lines.last().unwrap().as_str(), code), ("bye", Some(5)));

    helper.shell(
        2,
        "trap '' TERM; sleep 60 & echo $!; while :; do sleep 0.05; done",
    );
    let Said::Printed { line: child, .. } = helper.answer() else {
        panic!("no output")
    };
    helper.send(&stop(2));
    let (_, code, signal) = helper.end_of(2);
    assert_eq!((code, signal), (None, Some(9)));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!runs(&child));
    // Stopping what has ended does nothing.
    helper.send(&stop(2));
    assert_eq!(helper.run("echo on").0, ["on"]);
}

#[test]
fn conf_ci_09_nothing_of_a_job_runs_on_without_the_runner() {
    let mut helper = Helper::start();
    // One that has left its group and its parent, as a server does.
    let script = "perl -MPOSIX -e '$| = 1; exit if fork; POSIX::setsid(); \
        print \"$$\\n\"; sleep 60'; sleep 0.2";
    let (lines, _) = helper.run(script);
    helper.shell(2, "echo $$; sleep 60");
    let Said::Printed { line: other, .. } = helper.answer() else {
        panic!("no output")
    };
    assert!(runs(&lines[0]) && runs(&other));
    // The runner has gone without a word.
    helper.orders = None;
    helper.wait();
    assert!(!runs(&lines[0]) && !runs(&other));
}

#[test]
fn conf_ci_10_files_are_written_and_read() {
    let mut helper = Helper::start();
    let (lines, _) = helper.run("mktemp -d");
    let path = |name: &str| format!("{}/{name}", lines[0]);
    let write = |path: String, content: &[u8], is_executable| Order::Write {
        path,
        content: Bytes(content.to_vec()),
        is_executable,
    };
    helper.send(&write(path("a/b"), b"#!/bin/sh\necho ran\n", true));
    assert_eq!(helper.answer(), Said::Written);
    assert_eq!(helper.run(&path("a/b")).0, ["ran"]);
    let read = |path: String, most| Order::Read {
        path,
        from: 0,
        most,
    };
    for (name, most, content, is_whole) in [
        ("a/b", 9, &b"#!/bin/sh"[..], false),
        ("a/b", 19, b"#!/bin/sh\necho ran\n", true),
    ] {
        helper.send(&read(path(name), most));
        assert_eq!(helper.file(), (content.to_vec(), is_whole), "{name}");
    }
    helper.send(&read(path("none"), 9));
    assert_eq!(helper.answer(), Said::Missing);
    helper.run(&format!("mkfifo {}", path("pipe")));
    for name in ["pipe", "a"] {
        helper.send(&read(path(name), 9));
        assert!(matches!(helper.answer(), Said::Failed { .. }), "{name}");
    }
    for name in ["pipe", "a"] {
        helper.send(&write(path(name), b"", false));
        assert!(matches!(helper.answer(), Said::Failed { .. }), "{name}");
    }
    // A shorter text leaves nothing of the longer one.
    helper.send(&write(path("a/b"), b"x", false));
    assert_eq!(helper.answer(), Said::Written);
    helper.send(&read(path("a/b"), 9));
    assert_eq!(helper.file(), (b"x".to_vec(), true));
    helper.run(&format!("rm -r {}", lines[0]));
}

#[test]
fn conf_ci_10_a_port_of_a_service_is_at_localhost() {
    // A service that turns everything around once it has got all of it.
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = service.local_addr().unwrap();
    std::thread::spawn(move || {
        for connection in service.incoming() {
            let mut connection = connection.unwrap();
            let mut text = Vec::new();
            connection.read_to_end(&mut text).unwrap();
            text.reverse();
            connection.write_all(&text).unwrap();
        }
    });
    let mut helper = Helper::start();
    helper.send(&Order::Forward {
        port: None,
        to,
        is_udp: false,
    });
    let Said::Listening { port } = helper.answer() else {
        panic!("no port")
    };
    let sent: Vec<u8> = (0..1_000_000_u32).map(|i| (i % 251) as u8).collect();
    for _ in 0..3 {
        let mut connection = TcpStream::connect(("127.0.0.1", port)).unwrap();
        connection.write_all(&sent).unwrap();
        connection.shutdown(Shutdown::Write).unwrap();
        let mut got = Vec::new();
        connection.read_to_end(&mut got).unwrap();
        got.reverse();
        assert!(got == sent, "{} bytes", got.len());
    }
    // One that's taken can't be used twice.
    let port = Some(port);
    helper.send(&Order::Forward {
        port,
        to,
        is_udp: false,
    });
    assert!(matches!(helper.answer(), Said::Failed { .. }));
}
