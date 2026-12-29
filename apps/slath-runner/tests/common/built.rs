// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The program that is tested.

/// The one of this build, unless another is named: a release tests the one
/// that it publishes.
pub fn runner_bin() -> String {
    let built = std::env::var("SLATH_RUNNER_BIN");
    built.unwrap_or_else(|_| env!("CARGO_BIN_EXE_slath-runner").to_owned())
}
