// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The expressions between `${{` and `}}`.

mod compare;
mod value;

pub use value::{Object, Value};
