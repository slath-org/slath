// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Where the actions of other repositories are, below
//! `/tasks/{id}/actions`. A workflow names them as on GitHub, and the server
//! may have them in another place.

use serde::{Deserialize, Serialize};

/// How many can be asked for at once.
pub const MAX_ACTIONS: usize = 100;

/// `POST /tasks/{id}/actions/find`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindActions {
    pub actions: Vec<WantedAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WantedAction {
    /// As the workflow names it: `owner/name`.
    pub repository: String,
    /// The full hash.
    pub commit: String,
}

/// One for each that was asked for, in the same order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundActions {
    pub actions: Vec<FoundAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundAction {
    /// The repository on this server that has the commit.
    Repository(String),
    /// Why there's none.
    Problem(String),
}
