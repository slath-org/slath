// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Published actions with a real Node.js. `just test-runner` fetches the
//! versions that `docs/ci/actions.md` names, and runs this without a
//! network.
#![allow(clippy::unwrap_used, dead_code)]

mod common;

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use slath_runner_protocol::report::JobResult;

use common::{Job, run, with, write};

/// What Node.js, and so the folders for most tools, Go, and the folder for
/// Java call this machine.
const ARCH: (&str, &str, &str) = match std::env::consts::ARCH.as_bytes() {
    b"aarch64" => ("arm64", "arm64", "aarch64"),
    _ => ("x64", "amd64", "x64"),
};

/// A tool that only tells its version, in the way that Go does.
fn tool(tools: &Path, name: &str, version: &str, says: &str) {
    let at = tools.join(name).join(version);
    let program = at.join(ARCH.0).join("bin").join(name.to_ascii_lowercase());
    let script = format!("#!/bin/sh\n[ \"$1\" = env ] && echo {{}} || echo {says}\n");
    write(&program, &script);
    let program = program.to_str().unwrap();
    let made = Command::new("chmod").args(["+x", program]).status();
    assert!(made.unwrap().success());
    write(&at.join(format!("{}.complete", ARCH.0)), "");
}

fn uses(name: &str, inputs: &[(&str, &str)]) -> Value {
    let inputs = inputs.iter();
    let inputs = inputs.map(|(name, value)| json!({"name": name, "value": value}));
    let mut step = with("", json!({}));
    let action = json!({"local": format!("./{name}")});
    step["action"] = json!({"use": {"action": action, "with": inputs.collect::<Vec<_>>()}});
    step
}

#[test]
#[ignore = "needs Node.js and published actions; run `just test-runner`"]
fn conf_ci_10_published_actions_find_the_tools_of_an_image() {
    let there = TcpStream::connect("github.com:443");
    assert!(there.is_err(), "this has to run without a network");
    let of = |name: &str| std::env::var(name).unwrap();
    let tools = tempfile::tempdir().unwrap();
    for (name, version) in [("go", "1.27.1"), ("Python", "3.14.1")] {
        tool(
            tools.path(),
            name,
            version,
            &format!("{name} version {name}{version} linux/{}", ARCH.1),
        );
    }
    // The real one, since the action tries out whether it works.
    let node = PathBuf::from(of("SLATH_NODE"));
    let version = Command::new(&node).arg("--version").output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    let at = tools
        .path()
        .join("node")
        .join(version.trim().trim_start_matches('v'));
    write(&at.join(format!("{}.complete", ARCH.0)), "");
    let own = node.parent().and_then(Path::parent).unwrap();
    std::os::unix::fs::symlink(own, at.join(ARCH.0)).unwrap();
    let java = "Java_Temurin-Hotspot_jdk/25.0.1-8";
    let java = format!("{java}/{}", ARCH.2);
    write(&tools.path().join(&java).join("bin/java"), "");
    write(&tools.path().join(format!("{java}.complete")), "");

    let start = format!(
        "cp -r {}/* .; dirname {} >> $GITHUB_PATH",
        of("SLATH_ACTIONS"),
        of("SLATH_NODE")
    );
    let mut job = Job::new(&json!([
        run(&start),
        uses("setup-python", &[("python-version", "3.14")]),
        uses("setup-go", &[("go-version", "1.27"), ("cache", "false")]),
        uses(
            "setup-java",
            &[("java-version", "25"), ("distribution", "temurin")]
        ),
        uses("setup-node", &[("node-version", version.trim())]),
        run("command -v node; node --version; go; python; echo ${JAVA_HOME#$RUNNER_TOOL_CACHE/}"),
    ]));
    job.task["limits"]["output_bytes"] = json!(100_000);
    let place: &'static str = Box::leak(tools.path().to_str().unwrap().into());
    job.image = vec![("RUNNER_TOOL_CACHE", place)];
    let done = job.run();
    let log = done.log.join("\n");
    assert_eq!(done.end.result, JobResult::Success, "{log}");
    let expected = [
        &format!("{}/{}/bin/node", at.to_str().unwrap(), ARCH.0),
        version.trim(),
        &format!("go version go1.27.1 linux/{}", ARCH.1),
        &format!("Python version Python3.14.1 linux/{}", ARCH.1),
        &java,
    ];
    assert!(log.contains(&expected.join("\n")), "{log}");
}
