// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sensitive paths: files that steer what runs, who reviews, what the
//! secret scanner allows, or what agents are told. Bots can't change them,
//! and on a protected target a merge request that changes them needs a
//! maintainer's approval. Instances and repositories add to the
//! built-in list; nothing takes from it.

use crate::secret_scan::glob_match;

/// Built-in globs; they always apply, whatever a repository adds.
pub const DEFAULTS: &[&str] = &[
    // CI workflows.
    ".slath/workflows/**",
    ".github/workflows/**",
    ".gitea/workflows/**",
    ".forgejo/workflows/**",
    // Slath's own files, such as the secret-scan allowlist.
    ".slath/**",
    // Owner files and code owners.
    "**/OWNERS.toml",
    "CODEOWNERS",
    ".github/CODEOWNERS",
    ".gitea/CODEOWNERS",
    "docs/CODEOWNERS",
    // Agent instructions.
    "**/AGENTS.md",
    "**/AGENT.md",
    "**/CLAUDE.md",
    "**/GEMINI.md",
    ".github/copilot-instructions.md",
    ".github/instructions/**",
    ".cursorrules",
    ".cursor/rules/**",
    ".windsurfrules",
    ".clinerules",
    "REVIEW.md",
];

/// The CI workflow globs of [`DEFAULTS`], also the built-in path class `ci`.
pub const CI: &[&str] = &[
    ".slath/workflows/**",
    ".github/workflows/**",
    ".gitea/workflows/**",
    ".forgejo/workflows/**",
];

/// The owner-file and code-owner globs of [`DEFAULTS`], also the built-in
/// path class `owners`.
pub const OWNERS: &[&str] = &[
    "**/OWNERS.toml",
    "CODEOWNERS",
    ".github/CODEOWNERS",
    ".gitea/CODEOWNERS",
    "docs/CODEOWNERS",
];

/// The agent instruction globs of [`DEFAULTS`], also the built-in path
/// class `instructions`.
pub const INSTRUCTIONS: &[&str] = &[
    "**/AGENTS.md",
    "**/AGENT.md",
    "**/CLAUDE.md",
    "**/GEMINI.md",
    ".github/copilot-instructions.md",
    ".github/instructions/**",
    ".cursorrules",
    ".cursor/rules/**",
    ".windsurfrules",
    ".clinerules",
    "REVIEW.md",
];

/// Most globs a repository may add.
pub const MAX_EXTRA: usize = 100;
/// Longest glob a repository may add, in bytes.
pub const MAX_GLOB_BYTES: usize = 255;

/// Why a repository's glob is refused, if it is.
#[must_use]
pub fn invalid_glob(glob: &str) -> Option<&'static str> {
    if glob.is_empty() {
        return Some("is empty");
    }
    if glob.len() > MAX_GLOB_BYTES {
        return Some("is longer than 255 bytes");
    }
    if glob.starts_with('/') || glob.ends_with('/') {
        return Some("must not start or end with /");
    }
    if glob.chars().any(char::is_control) {
        return Some("contains control characters");
    }
    if glob
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Some("has an empty, . or .. segment");
    }
    None
}

/// Whether every path `glob` can match lies inside `scope`'s globs, as
/// far as can be told without guessing: `glob` equals a scope glob, a
/// scope glob `d/**` (or `**`) covers its part before the first wildcard,
/// or it has no wildcard and a scope glob matches it. Anything else is
/// outside, even when it might fit.
#[must_use]
pub fn glob_within(glob: &str, scope: &[String]) -> bool {
    let wild = |g: &str| g.find(['*', '?', '[']);
    let literal = &glob[..wild(glob).unwrap_or(glob.len())];
    scope.iter().any(|s| {
        s == glob
            || s == "**"
            || s.strip_suffix("/**")
                .is_some_and(|dir| wild(dir).is_none() && literal.starts_with(&format!("{dir}/")))
            || (wild(glob).is_none() && glob_match(s.as_bytes(), glob.as_bytes()))
    })
}

/// Whether some path might match both globs, as far as their parts
/// before the first wildcard tell: one of those starts with the other,
/// ASCII case-insensitively. It errs towards yes (`src/*.rs` and
/// `src/*.py` may meet), so it never misses globs that do meet.
#[must_use]
pub fn globs_may_meet(a: &str, b: &str) -> bool {
    let literal = |g: &str| g[..g.find(['*', '?', '[']).unwrap_or(g.len())].to_ascii_lowercase();
    let (a, b) = (literal(a), literal(b));
    a.starts_with(&b) || b.starts_with(&a)
}

/// The defaults, the instance's globs, and a repository's own.
#[derive(Debug, Clone, Default)]
pub struct SensitivePaths {
    instance: Vec<String>,
    extra: Vec<String>,
}

impl SensitivePaths {
    /// `instance`: `[sensitive_paths] extra` of the configuration;
    /// `extra`: the repository's own.
    #[must_use]
    pub fn new(instance: Vec<String>, extra: Vec<String>) -> Self {
        Self { instance, extra }
    }

    /// The globs the instance adds for every repository.
    #[must_use]
    pub fn instance(&self) -> &[String] {
        &self.instance
    }

    /// The repository's own globs.
    #[must_use]
    pub fn extra(&self) -> &[String] {
        &self.extra
    }

    /// Whether `path` (from the repository root) is sensitive. ASCII case
    /// doesn't matter: some file systems and tools treat `agents.md` as
    /// `AGENTS.md`.
    #[must_use]
    pub fn matches(&self, path: &[u8]) -> bool {
        let path = path.to_ascii_lowercase();
        DEFAULTS
            .iter()
            .copied()
            .chain(self.instance.iter().map(String::as_str))
            .chain(self.extra.iter().map(String::as_str))
            .any(|g| glob_match(g.to_ascii_lowercase().as_bytes(), &path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_meet_when_one_literal_part_starts_the_other() {
        for (a, b) in [
            ("db/**", "db/migrations/**"),
            ("**/Cargo.toml", "src/**"),
            ("SRC/main.rs", "src/*.py"),
            ("docs/api/*.json", "docs/**"),
        ] {
            assert!(globs_may_meet(a, b), "{a} {b}");
            assert!(globs_may_meet(b, a), "{b} {a}");
        }
        for (a, b) in [
            ("src/**", "docs/**"),
            ("web/a.ts", "web/b*"),
            ("db/x", "dbx/**"),
        ] {
            assert!(!globs_may_meet(a, b), "{a} {b}");
        }
    }

    #[test]
    fn globs_within_a_scope_are_only_those_that_surely_fit() {
        let scope = vec!["src/**".to_owned(), "docs/*.md".to_owned()];
        for inside in [
            "src/**",
            "src/a/**",
            "src/a*.rs",
            "src/x.rs",
            "docs/*.md",
            "docs/a.md",
        ] {
            assert!(glob_within(inside, &scope), "{inside}");
        }
        for outside in [
            "**",
            "src*",
            "srcx/a.rs",
            "docs/**",
            "docs/a/*.md",
            "README.md",
        ] {
            assert!(!glob_within(outside, &scope), "{outside}");
        }
        assert!(glob_within("anything/**", &["**".to_owned()]));
        assert!(!glob_within("a.rs", &[]));
    }

    #[test]
    fn defaults_cover_each_kind() {
        let s = SensitivePaths::default();
        for p in [
            ".slath/workflows/ci.yml",
            ".github/workflows/release.yaml",
            ".gitea/workflows/a/b.yml",
            ".forgejo/workflows/x.yml",
            ".slath/REVIEWERS",
            ".slath/secret-scan.toml",
            "CODEOWNERS",
            ".github/CODEOWNERS",
            "AGENTS.md",
            "crates/core/AGENTS.md",
            "CLAUDE.md",
            "deep/down/claude.md",
            "GEMINI.md",
            ".github/copilot-instructions.md",
            ".github/instructions/rust.instructions.md",
            ".cursorrules",
            ".cursor/rules/style.mdc",
            "REVIEW.md",
            "agents.md",
        ] {
            assert!(s.matches(p.as_bytes()), "{p}");
        }
        for p in [
            "README.md",
            "src/workflows/ci.yml",
            "docs/AGENTS.md.bak",
            "my-AGENTS.md",
            "github/workflows/ci.yml",
            "sub/CODEOWNERS",
            "sub/REVIEW.md",
        ] {
            assert!(!s.matches(p.as_bytes()), "{p}");
        }
    }

    #[test]
    fn repositories_add_globs() {
        let s = SensitivePaths::new(
            vec!["infra/**".into()],
            vec!["deploy/**".into(), "Makefile".into()],
        );
        assert!(s.matches(b"infra/main.tf"), "the instance's");
        assert!(s.matches(b"deploy/prod/values.yaml"));
        assert!(s.matches(b"makefile"));
        assert!(s.matches(b"AGENTS.md"), "defaults stay");
        assert!(!s.matches(b"src/deploy.rs"));
    }

    #[test]
    fn defaults_are_their_groups() {
        let groups: Vec<&str> = CI
            .iter()
            .chain([".slath/**"].iter())
            .chain(OWNERS)
            .chain(INSTRUCTIONS)
            .copied()
            .collect();
        assert_eq!(groups, DEFAULTS);
    }

    #[test]
    fn globs_are_checked() {
        for bad in ["", "/abs", "dir/", "a//b", "../up", "a/./b", "x\ny"] {
            assert!(invalid_glob(bad).is_some(), "{bad:?}");
        }
        assert!(invalid_glob(&"a".repeat(256)).is_some());
        for good in ["deploy/**", "*.tf", "infra/?/main.tf", "Makefile"] {
            assert_eq!(invalid_glob(good), None, "{good}");
        }
    }
}
