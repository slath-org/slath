// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git access for Slath.
//!
//! All Git processes are spawned by [`runner::Runner`]. No other code in the
//! workspace may run `git` (enforced by `scripts/guards.sh`). User-supplied
//! revisions, paths, and ref names reach Git only through the validated types
//! in [`args`].
#![forbid(unsafe_code)]

pub mod aftermath;
pub mod args;
pub mod browse;
pub mod changes;
pub mod checkout;
pub mod code_search;
pub mod commit;
pub mod diff;
pub mod durable;
pub mod error;
pub mod forks;
pub mod import;
pub mod inventory;
pub mod ipc;
pub mod linemap;
pub mod merge;
pub mod object;
pub mod overlay;
pub mod refs;
pub mod remote;
pub mod runner;
pub mod scan;
pub mod ssh;
pub mod storage;
pub mod transport;
pub mod version;

pub use error::{GitError, LimitKind};
pub use object::{ObjectId, ObjectReader};
pub use runner::{Runner, RunnerConfig};
