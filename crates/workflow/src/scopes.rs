// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which contexts and functions an expression may use in which place.
//! `slath` holds the same as `github`.

use crate::expr::Scope;

/// Known when a run starts.
pub(crate) const RUN: Scope<'static> = Scope {
    contexts: &["github", "slath", "inputs", "vars"],
    functions: &[],
};
