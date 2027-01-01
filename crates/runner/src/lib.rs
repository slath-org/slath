// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The CI runner: takes jobs from a Slath server and runs them.

mod actions;
mod artifacts;
mod cache;
pub mod checkout;
pub mod client;
pub mod command;
pub mod config;
mod copies;
mod datagrams;
pub mod engine;
pub mod env_file;
mod files;
pub mod git;
pub mod hash;
pub mod inside;
pub mod job;
mod leftovers;
pub mod log;
pub mod mask;
pub mod pack;
pub mod place;
mod removal;
pub mod space;
pub mod state;
pub mod steps;
pub mod store;
mod tarball;
pub mod wire;
pub mod work;
