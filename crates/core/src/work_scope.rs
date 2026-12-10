// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A work order's path scope as agent context: which instruction files
//! lie on the way from the repository root to the scope, in the order an
//! agent reads them, and the commands that check out only the scope with
//! Git or jj. The scope is a list of path globs in the sensitive-paths
//! syntax; these rules look only at each glob's part before its first
//! wildcard, and err towards delivering.

use serde::Serialize;

use crate::sensitive_paths::globs_may_meet;

/// The part of `glob` before its first wildcard.
fn literal(glob: &str) -> &str {
    &glob[..glob.find(['*', '?', '[']).unwrap_or(glob.len())]
}

/// The folder an instruction file applies to: the one that holds it, or,
/// for a file inside a hidden folder (`.cursor/rules/x.mdc`), the one that
/// holds the first hidden folder. `""` is the root.
#[must_use]
pub fn instruction_folder(path: &str) -> &str {
    let mut end = 0;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        // The last part is the file itself.
        if parts.peek().is_none() || part.starts_with('.') {
            break;
        }
        end += part.len() + 1;
    }
    path[..end].trim_end_matches('/')
}

/// Whether `folder` is on the way from the root to `scope`: the root
/// always is; another folder when a scope glob may meet everything under
/// it.
#[must_use]
pub fn on_the_way(folder: &str, scope: &[String]) -> bool {
    folder.is_empty() || {
        let under = format!("{folder}/**");
        scope.iter().any(|g| globs_may_meet(g, &under))
    }
}

/// The instruction files of `paths` that lie on the way to `scope`,
/// ordered from the root down: by their folder's depth, then by path.
#[must_use]
pub fn scoped_instructions<'a>(paths: &[&'a str], scope: &[String]) -> Vec<&'a str> {
    let mut out: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|p| on_the_way(instruction_folder(p), scope))
        .collect();
    let depth = |p: &str| {
        let f = instruction_folder(p);
        if f.is_empty() {
            0
        } else {
            f.matches('/').count() + 1
        }
    };
    out.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
    out
}

/// Commands that check out only a scope's directories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SparseCheckout {
    pub directories: Vec<String>,
    pub git: String,
    pub jj: String,
}

/// The directories a scope needs, or `None` when a glob reaches the root
/// folder (its part before the first wildcard has no `/`), so nothing
/// narrows. Each is a glob's literal part cut after its last `/`, without
/// those inside another, sorted.
#[must_use]
pub fn scope_directories(scope: &[String]) -> Option<Vec<String>> {
    if scope.is_empty() {
        return None;
    }
    let mut dirs = Vec::new();
    for g in scope {
        let (dir, _) = literal(g).rsplit_once('/')?;
        if dir.is_empty() {
            return None;
        }
        dirs.push(dir.to_owned());
    }
    dirs.sort();
    dirs.dedup();
    let inside = |d: &String, all: &[String]| {
        all.iter().any(|o| {
            o != d && d.starts_with(o.as_str()) && d.as_bytes().get(o.len()) == Some(&b'/')
        })
    };
    let kept: Vec<String> = dirs.iter().filter(|d| !inside(d, &dirs)).cloned().collect();
    Some(kept)
}

/// The sparse-checkout commands for `scope`, or `None` when nothing
/// narrows (see [`scope_directories`]).
#[must_use]
pub fn sparse_checkout(scope: &[String]) -> Option<SparseCheckout> {
    let directories = scope_directories(scope)?;
    let git: Vec<String> = directories.iter().map(|d| shell_quote(d)).collect();
    let jj: Vec<String> = directories
        .iter()
        .map(|d| {
            if d.starts_with('-') {
                format!("--add={}", shell_quote(d))
            } else {
                format!("--add {}", shell_quote(d))
            }
        })
        .collect();
    Some(SparseCheckout {
        git: format!("git sparse-checkout set --cone -- {}", git.join(" ")),
        jj: format!("jj sparse set --clear {}", jj.join(" ")),
        directories,
    })
}

/// `s` quoted for a POSIX shell.
#[must_use]
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=+:@%,".contains(&b))
    {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(globs: &[&str]) -> Vec<String> {
        globs.iter().map(|g| (*g).to_owned()).collect()
    }

    #[test]
    fn a_files_folder_is_its_own_or_the_one_holding_a_hidden_folder() {
        for (path, folder) in [
            ("AGENTS.md", ""),
            ("apps/AGENTS.md", "apps"),
            ("apps/web/CLAUDE.md", "apps/web"),
            (".cursorrules", ""),
            (".cursor/rules/style.mdc", ""),
            (".github/instructions/a/b.md", ""),
            ("apps/web/.cursor/rules/x.mdc", "apps/web"),
            ("apps/.hidden/AGENTS.md", "apps"),
        ] {
            assert_eq!(instruction_folder(path), folder, "{path}");
        }
    }

    #[test]
    fn instructions_on_the_way_come_from_the_root_down() {
        let files = [
            "AGENTS.md",
            "CLAUDE.md",
            ".cursor/rules/style.mdc",
            "apps/AGENTS.md",
            "apps/api/AGENTS.md",
            "apps/web/AGENTS.md",
            "apps/web/src/AGENTS.md",
            "apps/web/.cursor/rules/x.mdc",
            "apps/webby/AGENTS.md",
            "libs/AGENTS.md",
        ];
        assert_eq!(
            scoped_instructions(&files, &scope(&["apps/web/**"])),
            [
                ".cursor/rules/style.mdc",
                "AGENTS.md",
                "CLAUDE.md",
                "apps/AGENTS.md",
                "apps/web/.cursor/rules/x.mdc",
                "apps/web/AGENTS.md",
                "apps/web/src/AGENTS.md",
            ]
        );
        // Two scope directories; a file glob reaches its own folder.
        assert_eq!(
            scoped_instructions(&files, &scope(&["apps/api/main.rs", "libs/*.rs"])),
            [
                ".cursor/rules/style.mdc",
                "AGENTS.md",
                "CLAUDE.md",
                "apps/AGENTS.md",
                "libs/AGENTS.md",
                "apps/api/AGENTS.md",
            ]
        );
        // A glob that starts with a wildcard may reach anything.
        assert_eq!(
            scoped_instructions(&files, &scope(&["**/*.rs"])).len(),
            files.len()
        );
        // Case doesn't keep a file out.
        assert!(
            scoped_instructions(&files, &scope(&["Apps/Web/**"])).contains(&"apps/web/AGENTS.md")
        );
    }

    #[test]
    fn sparse_commands_select_the_scope_directories() {
        let s = sparse_checkout(&scope(&[
            "apps/web/**",
            "apps/web/src/*.rs",
            "-odd/x.rs",
            "docs/it's/*",
        ]))
        .expect("narrows");
        assert_eq!(s.directories, ["-odd", "apps/web", "docs/it's"]);
        assert_eq!(
            s.git,
            "git sparse-checkout set --cone -- -odd apps/web 'docs/it'\\''s'"
        );
        assert_eq!(
            s.jj,
            "jj sparse set --clear --add=-odd --add apps/web --add 'docs/it'\\''s'"
        );
    }

    #[test]
    fn a_scope_reaching_the_root_offers_no_sparse_checkout() {
        for globs in [
            &[][..],
            &["*.md"],
            &["**/*.rs"],
            &["apps/**", "Makefile"],
            &["a*/x"],
        ] {
            assert_eq!(sparse_checkout(&scope(globs)), None, "{globs:?}");
        }
        // A directory inside another goes.
        assert_eq!(
            scope_directories(&scope(&["apps/web/src/**", "apps/**"])),
            Some(vec!["apps".to_owned()])
        );
        // Prefix, not folder: apps-old isn't inside apps.
        assert_eq!(
            scope_directories(&scope(&["apps/**", "apps-old/**"])),
            Some(vec!["apps".to_owned(), "apps-old".to_owned()])
        );
    }

    #[test]
    fn shell_quoting_keeps_plain_words() {
        assert_eq!(shell_quote("apps/web"), "apps/web");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote(""), "''");
    }
}
