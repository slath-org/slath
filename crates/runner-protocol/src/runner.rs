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
}

/// The answer to [`Register`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registered {
    pub runner: String,
    /// For the `Authorization` header of every other call.
    pub credential: Secret,
}

/// `POST /tasks/next`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NextTask {
    /// It may have been updated since it registered.
    pub version: String,
    /// How many more jobs it could run now. With none, it only checks
    /// whether the server knows it, and gets its answer at once.
    pub free: u32,
}

/// The answer to [`NextTask`], which may take a while.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    /// Nothing to do if it's missing; ask again.
    pub task: Option<Task>,
}
