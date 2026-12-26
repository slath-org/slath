// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What jobs keep for jobs of later runs, below `/tasks/{id}/caches`.

use serde::{Deserialize, Serialize};

/// The longest key, in bytes.
pub const MAX_KEY: usize = 512;

/// How many beginnings of other keys can be asked for.
pub const MAX_RESTORE_KEYS: usize = 10;

/// `POST /tasks/{id}/caches/find`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Find {
    pub key: String,
    /// Beginnings of keys to take instead, the best first.
    #[serde(default)]
    pub restore_keys: Vec<String>,
    /// A SHA-256 of what else has to be the same.
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub cache: Option<Cache>,
}

/// An entry that the task's run can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    pub id: String,
    pub key: String,
    pub size: u64,
    pub sha256: String,
}

/// `POST /tasks/{id}/caches`, in the query. The body is the content, and
/// its size is in the header `Content-Length`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Save {
    pub key: String,
    /// As in [`Find`].
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Whether it was kept. Otherwise there was one with this key already.
    pub is_new: bool,
}

/// What's wrong with a key. The rules are those of GitHub, so that the same
/// file works there.
pub fn problem_with_key(key: &str) -> Option<&'static str> {
    if key.trim().is_empty() {
        Some("It needs a key.")
    } else if key.len() > MAX_KEY {
        Some("A key can have at most 512 bytes.")
    } else if key.contains(|c: char| c.is_control() || c == ',') {
        Some("A key can't contain commas or line breaks.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_10_keys_of_caches_are_those_of_github() {
        for good in ["a", "Linux-cargo-0a1b", "node modules/ü", &"a".repeat(512)] {
            assert_eq!(problem_with_key(good), None, "{good}");
        }
        for bad in ["", " ", "a,b", "a\nb", "a\0", &"a".repeat(513)] {
            assert!(problem_with_key(bad).is_some(), "{bad:?}");
        }
    }
}
