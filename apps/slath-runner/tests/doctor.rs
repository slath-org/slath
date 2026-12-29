// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath-runner doctor` on machines with something wrong. With an engine
//! that works it's tested in `engine.rs`.
#![allow(clippy::unwrap_used)]

#[path = "common/built.rs"]
mod built;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use slath_runner_lib::config::HAS_CONTAINERS;

/// A machine whose only programs are Git and what's in `bin`.
struct Machine(tempfile::TempDir);

impl Machine {
    fn new(config: &str) -> Self {
        let machine = Self(tempfile::tempdir().unwrap());
        let state = machine.path("state");
        std::fs::create_dir(&state).unwrap();
        set_mode(&state, 0o700);
        let config = format!("state_dir = {state:?}\n{config}");
        std::fs::write(machine.path("config.toml"), config).unwrap();
        std::fs::create_dir(machine.path("bin")).unwrap();
        machine.program("git", "echo git version 2.99.0");
        machine
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn program(&self, name: &str, script: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        set_mode(&path, 0o755);
    }

    /// Makes it a runner of a server that isn't there.
    fn register(&self, mode: &str) {
        let identity = json!({
            "server": "http://127.0.0.1:1", "runner": "r1", "name": "here",
            "credential": "the-credential", "mode": mode, "ephemeral": false,
        });
        let path = self.path("state/runner.json");
        std::fs::write(&path, identity.to_string()).unwrap();
        set_mode(&path, 0o600);
    }

    /// The findings as `code status`, and all that it prints.
    fn examine(&self) -> (Vec<String>, Value) {
        let mut doctor = Command::new(built::runner_bin());
        doctor.arg("--config").arg(self.path("config.toml"));
        doctor.args(["doctor", "--output", "json"]);
        let output = doctor.env("PATH", self.path("bin")).output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        assert!(!printed.contains("the-credential"));
        let all: Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(all["ok"], output.status.success());
        let checks = all["checks"].as_array().unwrap().iter();
        let checks = checks.map(|check| {
            let (status, fix) = (&check["status"], check["fix"].as_str().unwrap());
            // Whatever isn't well says what to do.
            assert_eq!(*status == "ok", fix.is_empty(), "{check}");
            let code = check["code"].as_str().unwrap();
            format!("{code} {}", status.as_str().unwrap())
        });
        // How full this disk is doesn't matter here.
        let checks = checks.filter(|check| !check.starts_with("disk.low "));
        (checks.collect(), all.clone())
    }
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn doctor_says_what_is_missing() {
    let machine = Machine::new("");
    let (checks, all) = machine.examine();
    let expected = [
        "config.valid ok",
        "runner.registered warn",
        "git.works ok",
        "limits.memory ok",
        "engine.works fail",
    ];
    if HAS_CONTAINERS {
        assert_eq!(checks, expected);
        let why = all["checks"][4]["detail"].as_str().unwrap();
        assert!(
            why.contains("Podman: ") && why.contains("Docker: "),
            "{why}"
        );
    } else {
        assert_eq!(checks, expected[..3]);
    }

    std::fs::remove_file(machine.path("bin/git")).unwrap();
    assert!(machine.examine().0.contains(&"git.works fail".to_owned()));

    std::fs::write(machine.path("config.toml"), "job = 1").unwrap();
    assert_eq!(machine.examine().0, ["config.valid fail"]);
}

#[test]
fn doctor_finds_a_credential_that_others_can_read() {
    let machine = Machine::new("");
    machine.register("host");
    let expected = [
        "config.valid ok",
        "runner.registered ok",
        "server.reachable fail",
        "git.works ok",
    ];
    // As root there's one more, about just that.
    let checks = |machine: &Machine| {
        let mut checks = machine.examine().0;
        checks.retain(|check| check != "host.user warn");
        checks
    };
    assert_eq!(checks(&machine), expected);
    for (name, mode) in [("state/runner.json", 0o640), ("state", 0o711)] {
        let path = machine.path(name);
        let before = path.metadata().unwrap().permissions();
        set_mode(&path, mode);
        assert_eq!(checks(&machine)[2], "runner.private fail", "{name}");
        std::fs::set_permissions(&path, before).unwrap();
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "jobs run without containers")]
fn doctor_looks_at_the_engine() {
    let machine = Machine::new("jobs = 3\n[container]\nmemory_mib = 1000000000\n");
    // A daemon that runs as root.
    machine.program(
        "docker",
        "case \"$*\" in\n\
         version*) echo 29.9 ;;\n\
         *SecurityOptions*) printf '[\"name=seccomp\"]\\noverlay2\\n/nowhere\\n' ;;\n\
         *) echo no such thing >&2; exit 1 ;;\n\
         esac",
    );
    machine.register("container");
    let (checks, all) = machine.examine();
    // Only if they should.
    assert!(
        !checks
            .iter()
            .any(|check| check.starts_with("engine.images"))
    );
    let expected = [
        "limits.memory warn",
        "engine.works ok",
        "engine.rootless warn",
    ];
    assert_eq!(checks[4..7], expected, "{checks:?}");
    assert_eq!(all["checks"][5]["detail"], "Docker 29.9");
    assert!(checks[7].starts_with("engine.container "), "{checks:?}");
}

/// The codes in the program, so that none is forgotten.
#[test]
fn conf_docs_01_every_code_is_in_the_guide() {
    let guide = include_str!("../../../docs/ci/runner-operation.md");
    let program = include_str!("../src/doctor.rs");
    let is_code = |text: &&str| {
        let mut parts = text.split('.');
        let is_word = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase());
        parts.clone().count() == 2 && parts.all(is_word)
    };
    let mut codes: Vec<&str> = program.split('"').filter(is_code).collect();
    codes.sort_unstable();
    codes.dedup();
    assert!(codes.len() >= 14, "{codes:?}");
    for code in &codes {
        assert!(guide.contains(&format!("\n| `{code}` | ")), "{code}");
    }
    let listed = guide.lines().filter(|line| line.starts_with("| `"));
    assert_eq!(listed.count(), codes.len(), "the guide has one that's gone");
}

#[test]
fn conf_docs_01_the_guide_has_the_service_as_it_is() {
    let guide = include_str!("../../../docs/ci/runner-setup.md");
    let service = include_str!("../../../deploy/systemd/slath-runner.service");
    let (_, settings) = service.split_once("[Unit]").unwrap();
    assert!(guide.contains(&format!("[Unit]{settings}```")));

    // The one for macOS is part of a list there.
    let service = include_str!("../../../deploy/launchd/org.slath.runner.plist");
    let (_, settings) = service.split_once("<!DOCTYPE").unwrap();
    let settings = settings.trim_end().replace('\n', "\n   ");
    assert!(guide.contains(&format!("<!DOCTYPE{settings}\n   ```")));
}
