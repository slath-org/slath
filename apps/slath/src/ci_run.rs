// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci run`: runs what an event would start, on this machine and
//! without the server. What runs is decided by the server's code, and how
//! by the runner's.

#[expect(dead_code, reason = "the command comes in a later commit")]
mod space;
