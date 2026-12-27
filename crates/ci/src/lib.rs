// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server's CI logic. Nothing here does IO.
#![forbid(unsafe_code)]

pub mod again;
pub mod context;
pub mod difference;
pub mod estimate;
pub mod foreseen;
pub mod github;
pub mod group;
pub mod here;
pub mod own;
pub mod preview;
pub mod progress;
pub mod schedule;
pub mod settle;
pub mod start;
pub mod without;
