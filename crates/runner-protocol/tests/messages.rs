// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The messages as they stand on the wire. A change to an example here is
//! a change to the protocol: either the other side can ignore it, or it
//! needs a new version.
#![allow(clippy::unwrap_used)]

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use slath_runner_protocol::version::{CURRENT, Mismatch, Side, check};
use slath_runner_protocol::{
    About, Answer, Checks, Mode, NextTask, Offer, Register, Registered, Report, Task, Trust,
};

/// Reads and writes the message, also with fields it doesn't know.
fn round_trip<T: Serialize + DeserializeOwned>(message: &Value) -> T {
    let read = |message: &Value| serde_json::from_value::<T>(message.clone()).unwrap();
    assert_eq!(&serde_json::to_value(read(message)).unwrap(), message);
    let mut newer = message.clone();
    let added = add_unknown_fields(&mut newer);
    assert!(added > 0);
    assert_eq!(&serde_json::to_value(read(&newer)).unwrap(), message);
    read(message)
}

/// Adds a field to every object that isn't a map with names of its own.
fn add_unknown_fields(message: &mut Value) -> usize {
    match message {
        Value::Array(items) => items.iter_mut().map(add_unknown_fields).sum(),
        Value::Object(fields) => {
            let is_map = |name: &str| matches!(name, "contexts" | "secrets" | "outputs");
            // The name of a variant, such as `run`, isn't a field.
            let is_variant = fields.len() == 1
                && fields.keys().all(|name| {
                    [
                        "run", "use", "remote", "built_in", "local", "running", "finished",
                    ]
                    .contains(&name.as_str())
                });
            let inside = fields.iter_mut();
            let inside = inside.filter(|(name, value)| !is_map(name) || value.is_array());
            let added: usize = inside.map(|(_, value)| add_unknown_fields(value)).sum();
            if !is_variant {
                fields.insert("from_the_future".into(), json!({"a": [1]}));
            }
            added + 1
        }
        _ => 0,
    }
}

#[test]
fn a_runner_tells_how_it_is_set_up() {
    let about: About = round_trip(&json!({
        "version": "0.5.0",
        "jobs": 4,
        "containers": {
            "engine": "Podman",
            "version": "6.2.0",
            "is_rootless": true,
            "image": "docker.io/library/debian:13",
            "memory_bytes": 4_294_967_296_u64,
            "cpu_millis": 2000,
            "processes": 4096,
            "disk_bytes": 21_474_836_480_u64,
            "may_change_users": false,
            "may_build_images": false,
        },
    }));
    assert_eq!(about.jobs, 4);
    let checks: Checks = round_trip(&json!({
        "checks": [
            {"code": "engine.works", "status": "ok"},
            {"code": "disk.low", "status": "warn"},
            {"code": "git.works", "status": "fail"},
        ],
    }));
    assert_eq!(checks.checks.len(), 3);
}

#[test]
fn a_runner_registers_and_asks_for_work() {
    let register: Register = round_trip(&json!({
        "token": "one-time",
        "name": "builder",
        "version": "0.5.0",
        "os": "linux",
        "arch": "x86_64",
        "labels": ["linux", "big"],
        "mode": "container",
        "ephemeral": true,
    }));
    assert_eq!(register.token.expose(), "one-time");
    assert!(!format!("{register:?}").contains("one-time"));
    let _: Registered = round_trip(&json!({"runner": "r1", "credential": "secret"}));
    let _: NextTask = round_trip(&json!({"version": "0.5.0", "free": 2}));
    let nothing: Offer = round_trip(&json!({"task": null}));
    assert!(nothing.task.is_none());
}

#[test]
fn a_task_carries_the_whole_job() {
    let task: Task = round_trip(&json!({
        "id": "t1",
        "trust": "trusted",
        "job": {
            "id": "test",
            "name": "test (1.97)",
            "container": {"image": "rust:1.97", "env": [{"name": "A", "value": "${{ secrets.A }}"}]},
            "services": [{
                "name": "db",
                "image": "postgres:18",
                "env": [],
                "ports": [{"published": 5432, "inside": 5432, "udp": false}],
                "health": {
                    "command": "pg_isready",
                    "interval_ms": 1000,
                    "timeout_ms": null,
                    "start_period_ms": null,
                    "retries": 5,
                },
            }],
            "env": [{"name": "CI", "value": "true"}],
            "outputs": [{"name": "version", "value": "${{ steps.v.outputs.version }}"}],
            "steps": [
                {
                    "id": null, "name": null, "condition": null, "env": [],
                    "continue_on_error": null, "timeout_minutes": null,
                    "action": {"use": {
                        "action": {"built_in": "actions/checkout"},
                        "with": [{"name": "fetch-depth", "value": "0"}],
                    }},
                },
                {
                    "id": "v", "name": "Version", "condition": "success()", "env": [],
                    "continue_on_error": "true", "timeout_minutes": "5",
                    "action": {"run": {
                        "script": "make version", "shell": "bash", "working_directory": "a",
                    }},
                },
                {
                    "id": null, "name": null, "condition": null, "env": [],
                    "continue_on_error": null, "timeout_minutes": null,
                    "action": {"use": {
                        "action": {"remote": {
                            "repository": "acme/setup",
                            "path": "",
                            "commit": "0123456789abcdef0123456789abcdef01234567",
                        }},
                        "with": [],
                    }},
                },
                {
                    "id": null, "name": null, "condition": null, "env": [],
                    "continue_on_error": null, "timeout_minutes": null,
                    "action": {"use": {"action": {"local": "ci/build"}, "with": []}},
                },
            ],
        },
        "contexts": {
            "github": {"ref": "refs/heads/main", "event": {"size": 3, "forced": false}},
            "matrix": {"rust": 1.97, "os": ["linux", null]},
        },
        "secrets": {"A": "hunter2"},
        "token": "job-token",
        "limits": {
            "seconds": 3600,
            "log_bytes": 67_108_864,
            "output_bytes": 1_048_576,
            "report_bytes": 1_048_576,
        },
        "script_inputs": [["actions/github-script", "script"]],
    }));
    let shown = format!("{task:?}");
    assert!(!shown.contains("hunter2") && !shown.contains("job-token"));
}

#[test]
fn a_report_and_its_answer() {
    let _: Report = round_trip(&json!({
        "from": 7,
        "rows": [
            {"at_ms": 12, "step": 0, "text": "a \u{1b}[1mb"},
            {"at_ms": 13, "step": null, "text": ""},
        ],
        "steps": [
            {"step": 0, "state": {"finished": {
                "started_ms": 1, "took_ms": 11, "outcome": "ignored_failure",
            }}},
            {"step": 1, "state": {"running": {"started_ms": 13}}},
        ],
        "end": {"result": "error", "message": "no engine", "outputs": {"a": "1"}},
    }));
    let _: Answer = round_trip(&json!({"next_row": 9, "then": "cancel"}));
}

#[test]
fn another_version_is_refused_with_the_side_to_update() {
    for side in [Side::Server, Side::Runner] {
        assert_eq!(check(Some(&CURRENT.to_string()), side), Ok(CURRENT));
        for text in [None, Some(""), Some("one"), Some("-1")] {
            assert_eq!(check(text, side), Err(Mismatch::Missing));
        }
    }
    let message = |theirs: u32, side| {
        check(Some(&theirs.to_string()), side)
            .unwrap_err()
            .to_string()
    };
    // The server hears from a runner that's newer, then older.
    assert!(message(CURRENT + 1, Side::Runner).starts_with("update the Slath server:"));
    assert!(message(0, Side::Runner).starts_with("update slath-runner:"));
    // A runner hears from a server.
    assert!(message(CURRENT + 1, Side::Server).starts_with("update slath-runner:"));
    assert!(message(0, Side::Server).starts_with("update the Slath server:"));
}

#[test]
fn conf_ci_09_a_host_runs_only_trusted_jobs() {
    assert!(Mode::Host.may_run(Trust::Trusted));
    assert!(!Mode::Host.may_run(Trust::External));
    assert!(Mode::Container.may_run(Trust::External));
}
