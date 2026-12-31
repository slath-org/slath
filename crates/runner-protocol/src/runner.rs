// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! How a runner introduces itself and asks for work.

use serde::{Deserialize, Serialize};

use crate::{Secret, Task, Trust};

/// Where a runner runs its jobs. It's fixed when the runner registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Each job in a fresh container.
    Container,
    /// On the machine itself.
    Host,
}

impl Mode {
    /// Nothing keeps a job on a host from the machine, so only trusted
    /// ones may run there. The server doesn't offer others, and the runner
    /// refuses them.
    pub fn may_run(self, trust: Trust) -> bool {
        self == Self::Container || trust == Trust::Trusted
    }
}

/// `POST /register`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Register {
    /// Works once.
    pub token: Secret,
    pub name: String,
    /// The version of `slath-runner`.
    pub version: String,
    /// As Rust names them: `linux`, `macos`.
    pub os: String,
    /// As Rust names them: `x86_64`, `aarch64`.
    pub arch: String,
    pub labels: Vec<String>,
    pub mode: Mode,
    /// It takes one task and is gone.
    #[serde(default)]
    pub ephemeral: bool,
    /// See [`crate::this_machine`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// The answer to [`Register`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registered {
    pub runner: String,
    /// For the `Authorization` header of every other call.
    pub credential: Secret,
}

/// `POST /about`, each time the runner starts: how its machine is set up.
/// The server shows it to those who manage the runner. It never changes any
/// of it, so that nobody who takes over the server can weaken what keeps
/// jobs from the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub version: String,
    /// How many jobs it runs at once.
    pub jobs: u32,
    /// Missing if jobs run on the machine itself.
    pub containers: Option<Containers>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Containers {
    /// Such as `Podman`.
    pub engine: String,
    pub version: String,
    pub is_rootless: bool,
    /// For jobs that name none.
    pub image: String,
    /// What one container may use.
    pub memory_bytes: u64,
    pub cpu_millis: u64,
    pub processes: u32,
    /// For all containers of a job together.
    pub disk_bytes: u64,
    pub may_change_users: bool,
    /// It includes changing users.
    pub may_build_images: bool,
}

/// `POST /checks`: what `slath-runner doctor` has found. Details stay on
/// the machine, since they can name its directories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checks {
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// Such as `engine.works`; it stays the same.
    pub code: String,
    pub status: CheckStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

/// `POST /tasks/next`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NextTask {
    /// It may have been updated since it registered.
    pub version: String,
    /// How many more jobs it could run now. With none, it only checks
    /// whether the server knows it, and gets its answer at once.
    pub free: u32,
    /// Which machine it's on now, see [`crate::this_machine`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// The answer to [`NextTask`], which may take a while.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    /// Nothing to do if it's missing; ask again.
    pub task: Option<Task>,
    /// It's on the server's machine. Then it only gets trusted jobs in
    /// containers, and `slath-runner doctor` looks more closely.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_next_to_server: bool,
}
