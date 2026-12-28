// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure domain types: IDs, name validation, authorization policy (no IO).
//!
//! This crate must not depend on IO crates (database, network, filesystem,
//! processes). Everything here is deterministic apart from ID generation.
#![forbid(unsafe_code)]

pub mod authz;
pub mod change_identity;
pub mod change_source;
pub mod check_scope;
pub mod codeowners;
pub mod config;
pub mod content_trust;
pub mod context_record;
pub mod credential;
pub mod entire_import;
pub mod facts;
pub mod hidden_chars;
pub mod ids;
pub mod involvement;
pub mod lanes;
pub mod names;
pub mod net;
pub mod origin;
pub mod owners;
pub mod path_classes;
pub mod projects;
pub mod secret;
pub mod secret_scan;
pub mod sensitive_paths;
pub mod tiers;
pub mod tz;
pub mod work_scope;

pub use secret::Secret;
