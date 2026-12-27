// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sensitive paths: files that steer what runs, who reviews, what the
//! secret scanner allows, or what agents are told and may do. Bots can't change them,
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
    // Agent configuration.
    "**/.claude/**",
    "**/.mcp.json",
    "**/.codex/**",
    "**/.gemini/**",
    "**/.cursor/**",
    "**/.windsurf/**",
    "**/.clinerules/**",
    "**/.opencode/**",
    "**/opencode.json",
    "**/opencode.jsonc",
    "**/.kiro/**",
    "**/.junie/**",
    "**/.agents/**",
    "**/SKILL.md",
    ".github/agents/**",
    ".github/copilot/**",
    ".github/extensions/**",
    ".github/hooks/**",
    ".github/prompts/**",
    ".github/skills/**",
    ".github/mcp.json",
    ".github/lsp.json",
    "**/.vscode/**",
    "**/*.code-workspace",
    "**/.zed/**",
    "**/.devcontainer/**",
    "**/.devcontainer.json",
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

/// The agent configuration globs of [`DEFAULTS`], also the built-in path
/// class `agent-config`: what makes an agent or editor run something, start
/// a server, or skip a question on the machine of whoever opens the
/// checkout. The tools' whole folders, since they keep adding kinds of
/// files, and in any directory, since they read them where they're started.
pub const AGENT_CONFIG: &[&str] = &[
    // Tools with a folder of their own.
    "**/.claude/**",
    "**/.mcp.json",
    "**/.codex/**",
    "**/.gemini/**",
    "**/.cursor/**",
    "**/.windsurf/**",
    "**/.clinerules/**",
    "**/.opencode/**",
    "**/opencode.json",
    "**/opencode.jsonc",
    "**/.kiro/**",
    "**/.junie/**",
    // Skills of any tool.
    "**/.agents/**",
    "**/SKILL.md",
    // GitHub Copilot.
    ".github/agents/**",
    ".github/copilot/**",
    ".github/extensions/**",
    ".github/hooks/**",
    ".github/prompts/**",
    ".github/skills/**",
    ".github/mcp.json",
    ".github/lsp.json",
    // Editors.
    "**/.vscode/**",
    "**/*.code-workspace",
    "**/.zed/**",
    // Dev containers, whose first command runs on the host.
    "**/.devcontainer/**",
    "**/.devcontainer.json",
];

/// Whether a path is agent configuration by the built-in globs, and not an
/// instruction file.
#[must_use]
pub fn is_agent_config(path: &[u8]) -> bool {
    let path = path.to_ascii_lowercase();
    let is_one = |globs: &[&str]| {
        let mut globs = globs.iter().map(|g| g.to_ascii_lowercase());
        globs.any(|g| glob_match(g.as_bytes(), &path))
    };
    is_one(AGENT_CONFIG) && !is_one(INSTRUCTIONS)
}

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
#[derive(Debug, Clone)]
pub struct SensitivePaths {
    instance: Vec<String>,
    extra: Vec<String>,
    /// All of them in lower case, for the many paths of a large push.
    lower: Vec<String>,
}

impl Default for SensitivePaths {
    fn default() -> Self {
        Self::new(Vec::new(), Vec::new())
    }
}

impl SensitivePaths {
    /// `instance`: `[sensitive_paths] extra` of the configuration;
    /// `extra`: the repository's own.
    #[must_use]
    pub fn new(instance: Vec<String>, extra: Vec<String>) -> Self {
        let own = instance.iter().chain(&extra).map(String::as_str);
        let all = DEFAULTS.iter().copied().chain(own);
        Self {
            lower: all.map(str::to_ascii_lowercase).collect(),
            instance,
            extra,
        }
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
        self.lower.iter().any(|g| glob_match(g.as_bytes(), &path))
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
    fn an_instruction_file_is_no_configuration() {
        for config in [".cursor/mcp.json", ".Claude/Settings.json", "a/b/.vscode/x"] {
            assert!(is_agent_config(config.as_bytes()), "{config}");
        }
        for other in [
            ".cursor/rules/style.mdc",
            ".claude/CLAUDE.md",
            ".clinerules",
            "src/main.rs",
        ] {
            assert!(!is_agent_config(other.as_bytes()), "{other}");
        }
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
            ".claude/settings.json",
            "web/.claude/skills/deploy/scripts/run.sh",
            ".MCP.json",
            ".codex/config.toml",
            ".agents/skills/release/SKILL.md",
            "tools/lint/SKILL.md",
            ".github/hooks/pre.json",
            ".vscode/tasks.json",
            "app.code-workspace",
            ".devcontainer/devcontainer.json",
            "api/.devcontainer.json",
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
            "claude/settings.json",
            "docs/mcp.json",
            ".github/ISSUE_TEMPLATE/bug.md",
            ".github/dependabot.yml",
            "src/devcontainer.json",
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
            .chain(AGENT_CONFIG)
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
