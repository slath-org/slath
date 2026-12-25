// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which versions of the protocol a side understands.

use std::fmt;

/// The header with the sender's version, in every request and answer. It
/// stands outside the body, since another version's body may not be
/// readable.
pub const HEADER: &str = "slath-runner-protocol";

/// The version that this code speaks.
pub const CURRENT: u32 = 1;
/// The oldest version that this code still understands.
pub const OLDEST: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Server,
    Runner,
}

/// Why the two sides can't work together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// The other side didn't send a version.
    Missing,
    /// This side is too old for the other.
    Update { side: Side, theirs: u32 },
}

/// Reads the header that came from the `other` side.
pub fn check(header: Option<&str>, other: Side) -> Result<u32, Mismatch> {
    let theirs = header
        .and_then(|text| text.trim().parse().ok())
        .ok_or(Mismatch::Missing)?;
    let this = match other {
        Side::Server => Side::Runner,
        Side::Runner => Side::Server,
    };
    match theirs {
        OLDEST..=CURRENT => Ok(theirs),
        0..OLDEST => Err(Mismatch::Update {
            side: other,
            theirs,
        }),
        _ => Err(Mismatch::Update { side: this, theirs }),
    }
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(
                f,
                "the {HEADER} header is missing; is this really a Slath server and slath-runner?"
            ),
            Self::Update { side, theirs } => {
                let side = match side {
                    Side::Server => "the Slath server",
                    Side::Runner => "slath-runner",
                };
                write!(
                    f,
                    "update {side}: one side speaks version {theirs} of the runner protocol, \
                     the other {}",
                    if OLDEST == CURRENT {
                        format!("only {CURRENT}")
                    } else {
                        format!("{OLDEST} to {CURRENT}")
                    }
                )
            }
        }
    }
}

impl std::error::Error for Mismatch {}
