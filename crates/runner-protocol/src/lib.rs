// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What Slath's server and its CI runner say to each other: JSON over
//! HTTPS, below [`PATH`]. The runner always connects, so its machine needs
//! no open port.
//!
//! Both sides use these types and rules. A field that one side doesn't
//! know is ignored, so either may be newer within a [`version`].
#![forbid(unsafe_code)]

mod action;
mod artifact;
mod cache;
mod machine;
mod planned;
pub mod report;
mod runner;
mod secret;
mod task;
pub mod version;

pub use action::{FindActions, FoundAction, FoundActions, MAX_ACTIONS, WantedAction};
pub use artifact::{Artifact, Artifacts, Upload, problem_with_name};
pub use cache::{Cache, Find, Found, MAX_KEY, MAX_RESTORE_KEYS, Save, Saved, problem_with_key};
pub use machine::this_machine;
pub use report::{Answer, Outbox, Progress, Report};
pub use runner::{
    About, Check, CheckStatus, Checks, Containers, Mode, NextTask, Offer, Register, Registered,
};
pub use secret::Secret;
pub use task::{
    Action, Container, Health, Identity, Job, Limits, Port, Service, Shell, Source, Step, Task,
    Trust, Variable,
};

/// Where the server answers runners.
pub const PATH: &str = "/api/runner/v1";
