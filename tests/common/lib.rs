// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared helpers for Slath's integration test suites.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

pub mod ci_runner;
pub mod contract;
pub mod files;
pub mod fixtures;
pub mod http;
pub mod oidc;
pub mod schema;
pub mod server;
pub mod smtp;
pub mod sshd;
pub mod webauthn;
