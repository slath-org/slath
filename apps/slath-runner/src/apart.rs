// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a job could do to Slath on the same machine if it broke out of its
//! container: whatever the runner's user can.

use std::path::Path;

use rustix::fs::Access;

/// Whoever can write to one of these is root.
const SOCKETS: [&str; 3] = [
    "/run/docker.sock",
    "/var/run/docker.sock",
    "/run/podman/podman.sock",
];
/// Where Slath's packages and guides have its files.
const FILES: [&str; 3] = [
    "/var/lib/slath",
    "/etc/slath/master.key",
    "/run/slath/slath.sock",
];

/// Why this user doesn't keep a job from Slath, if so.
pub fn problem(is_engine_root: bool) -> Option<String> {
    let may = |path: &&str, access| rustix::fs::access(*path, access).is_ok();
    if rustix::process::getuid().is_root() {
        return Some("the runner runs as root".to_owned());
    }
    if let Some(socket) = SOCKETS.iter().find(|path| may(path, Access::WRITE_OK)) {
        return Some(format!("this user can become root with {socket}"));
    }
    if is_engine_root {
        return Some("the container engine runs as root".to_owned());
    }
    if let Some(file) = FILES.iter().find(|path| may(path, Access::READ_OK)) {
        return Some(format!("this user can read {file}"));
    }
    has_server(Path::new("/proc"))
        .then(|| "Slath runs as this user, who can change its files and its memory".to_owned())
}

/// Whether this user has power over a running server. Linux tells the
/// directory of a process only to those who do, and that includes whoever has
/// started its container without root.
fn has_server(proc: &Path) -> bool {
    let Ok(processes) = proc.read_dir() else {
        return false;
    };
    processes.flatten().any(|process| {
        let path = process.path();
        let Ok(command) = std::fs::read(path.join("cmdline")) else {
            return false;
        };
        is_server(&command) && path.join("cwd").read_link().is_ok()
    })
}

/// Whether it's the command line of `slath serve`, as Linux keeps it.
fn is_server(command: &[u8]) -> bool {
    let mut words = command.split(|byte| *byte == 0);
    let program = words.next().unwrap_or_default();
    program.rsplit(|byte| *byte == b'/').next() == Some(b"slath") && words.any(|w| w == b"serve")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_found_by_its_command() {
        assert!(is_server(b"/usr/local/bin/slath\0serve\0--config\0x\0"));
        assert!(is_server(b"slath\0--config\0x\0serve\0"));
        for other in [
            &b""[..],
            b"slath\0ci\0run\0",
            b"slath-runner\0serve\0",
            b"cat\0slath\0serve\0",
        ] {
            assert!(!is_server(other), "{}", String::from_utf8_lossy(other));
        }
    }

    #[test]
    fn only_whoever_has_power_over_a_server_finds_it() {
        let proc = tempfile::tempdir().unwrap();
        let process = proc.path().join("7");
        std::fs::create_dir(&process).unwrap();
        std::fs::write(process.join("cmdline"), b"slath\0serve\0").unwrap();
        // For others, the link can't be read.
        assert!(!has_server(proc.path()));
        std::os::unix::fs::symlink("/", process.join("cwd")).unwrap();
        assert!(has_server(proc.path()));
    }
}
