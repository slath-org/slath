// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What jobs keep, below `/tasks/{id}/artifacts`.

use serde::{Deserialize, Serialize};

/// The longest name of an artifact, in bytes.
pub const MAX_NAME: usize = 255;

/// `POST /tasks/{id}/artifacts`, in the query. The body is the content, and
/// its size is in the header `Content-Length`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    pub name: String,
    /// The name of the file if it's just one. It's sent as it is; several
    /// are a ZIP file.
    pub file: Option<String>,
    pub sha256: String,
    /// How many days to keep it; as long as the server does if it's
    /// missing.
    pub days: Option<u32>,
    /// Whether to replace another one of the same name.
    #[serde(default)]
    pub overwrite: bool,
}

/// An artifact of the task's run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub name: String,
    /// As in [`Upload`].
    pub file: Option<String>,
    pub size: u64,
    pub sha256: String,
}

/// `GET /tasks/{id}/artifacts`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifacts {
    pub artifacts: Vec<Artifact>,
}

/// What's wrong with a name, which has to work as the name of a file on
/// any system.
pub fn problem_with_name(name: &str) -> Option<&'static str> {
    let is_bad = |c: char| c.is_control() || "\":<>|*?\\/".contains(c);
    if name.is_empty() {
        Some("It needs a name.")
    } else if name.len() > MAX_NAME {
        Some("Its name can have at most 255 bytes.")
    } else if name.contains(is_bad) || matches!(name, "." | "..") {
        Some("Its name can't contain line breaks or any of \" : < > | * ? \\ /")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_10_names_work_on_any_system() {
        for good in ["artifact", "build-linux.x86_64", "Größe 1", ".hidden"] {
            assert_eq!(problem_with_name(good), None, "{good}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "a\nb", "a:b", "*", "a\0"] {
            assert!(problem_with_name(bad).is_some(), "{bad:?}");
        }
        assert!(problem_with_name(&"a".repeat(256)).is_some());
    }
}
