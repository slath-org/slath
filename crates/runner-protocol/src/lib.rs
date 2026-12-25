// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What Slath's server and its CI runner say to each other: JSON over
//! HTTPS, below [`PATH`]. The runner always connects, so its machine needs
//! no open port.
//!
//! Both sides use these types and rules. A field that one side doesn't
//! know is ignored, so either may be newer within a [`version`].
#![forbid(unsafe_code)]

mod runner;
mod secret;
mod task;
pub mod version;

pub use runner::{Mode, NextTask, Offer, Register, Registered};
pub use secret::Secret;
pub use task::{
    Action, Container, Health, Job, Limits, Port, Service, Shell, Source, Step, Task, Trust,
    Variable,
};

/// Where the server answers runners.
pub const PATH: &str = "/api/runner/v1";
