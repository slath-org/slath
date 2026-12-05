// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Converting a `CODEOWNERS` file to Slath's owner files. Slath never reads
//! `CODEOWNERS` as rules: a person asks for the conversion, reviews the
//! result in a merge request, and reads the report of what doesn't
//! convert exactly.
//!
//! Each line becomes a `[[files]]` table of the root `OWNERS.toml`, in
//! reverse order: in `CODEOWNERS` the last matching line wins, in an owner
//! file the first matching table does. Each table owns its files alone
//! (`inherit = false`), as a `CODEOWNERS` line does.

use std::fmt::Write as _;

/// Where `CODEOWNERS` is looked for, in GitHub's order.
pub const FILES: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// One rule line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 1-based.
    pub number: usize,
    pub pattern: String,
    /// As written, without the leading `@`.
    pub owners: Vec<String>,
}

/// Something that doesn't convert exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The line it's about; `None` for the whole file.
    pub line: Option<usize>,
    pub message: String,
}

/// The converted root `OWNERS.toml` and the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub toml: String,
    pub notes: Vec<Note>,
    /// Tables written.
    pub tables: usize,
}

/// The rule lines of `text`: blank lines and comments (`#` at the start
/// of a line) skipped; a `#` after whitespace starts a comment too.
#[must_use]
pub fn parse(text: &str) -> Vec<Line> {
    text.lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            let line = match raw.find(" #").or_else(|| raw.find("\t#")) {
                Some(at) => &raw[..at],
                None => raw,
            };
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut words = line.split_whitespace();
            let pattern = words.next()?.to_owned();
            Some(Line {
                number: i + 1,
                pattern,
                owners: words
                    .map(|w| w.strip_prefix('@').unwrap_or(w).to_owned())
                    .collect(),
            })
        })
        .collect()
}

/// The Slath globs of a `CODEOWNERS` pattern, by GitHub's rules: a leading
/// or inner `/` anchors it to the root, otherwise it matches in any
/// folder; a trailing `/` means a folder and everything below it, and a
/// name without wildcards matches a file or a folder of that name.
///
/// # Errors
///
/// Why the pattern can't be converted.
pub fn globs(pattern: &str) -> Result<Vec<String>, &'static str> {
    if pattern.contains('[') || pattern.contains('\\') || pattern.starts_with('!') {
        return Err("uses character ranges, escapes, or negation, which owner files don't have");
    }
    if pattern == "*" || pattern == "/*" || pattern == "**" || pattern == "/**" {
        return Ok(vec!["**".to_owned()]);
    }
    let folder = pattern.ends_with('/');
    let body = pattern.trim_end_matches('/');
    let anchored = body.starts_with('/') || body.contains('/');
    let body = body.trim_start_matches('/');
    if body.is_empty() {
        return Err("matches nothing");
    }
    let base = if anchored || body.starts_with("**") {
        body.to_owned()
    } else {
        format!("**/{body}")
    };
    let plain = !body.contains(['*', '?']);
    Ok(if folder {
        vec![format!("{base}/**")]
    } else if plain {
        // A file of that name, or a folder and everything below it.
        vec![base.clone(), format!("{base}/**")]
    } else {
        vec![base]
    })
}

/// Whether `owner` is an email address, which owner files don't take.
fn is_email(owner: &str) -> bool {
    owner.contains('@')
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Converts `lines`. `known` says whether a name is a user or a team of
/// the repository's organization.
#[must_use]
pub fn convert(lines: &[Line], known: &dyn Fn(&str) -> bool) -> Conversion {
    let mut notes = Vec::new();
    let mut toml = String::from(
        "# Converted from CODEOWNERS. The first matching table decides, as the\n\
         # last matching line did there; each table owns its files alone.\n",
    );
    let mut tables = 0;
    for l in lines.iter().rev() {
        let note = |notes: &mut Vec<Note>, m: String| {
            notes.push(Note {
                line: Some(l.number),
                message: m,
            });
        };
        let globs = match globs(&l.pattern) {
            Ok(g) => g,
            Err(why) => {
                note(&mut notes, format!("{} {why}; left out.", l.pattern));
                continue;
            }
        };
        let mut owners = Vec::new();
        for o in &l.owners {
            if is_email(o) {
                note(
                    &mut notes,
                    format!("{o} is an email address; owner files name users and teams; left out."),
                );
            } else if !known(o) {
                note(
                    &mut notes,
                    format!(
                        "{o} isn't a user or team of this repository's organization; left out."
                    ),
                );
            } else if !owners.contains(o) {
                owners.push(o.clone());
            }
        }
        let _ = writeln!(toml, "\n# Line {}: {}", l.number, l.pattern);
        toml.push_str("[[files]]\n");
        let list: Vec<String> = globs.iter().map(|g| quote(g)).collect();
        let _ = writeln!(toml, "paths = [{}]", list.join(", "));
        if owners.is_empty() {
            if !l.owners.is_empty() {
                note(
                    &mut notes,
                    format!(
                        "{} has no owner left, so its files need no owner; on GitHub they needed one.",
                        l.pattern
                    ),
                );
            }
            toml.push_str("exclude = true\n");
        } else {
            let list: Vec<String> = owners.iter().map(|o| quote(o)).collect();
            let _ = writeln!(toml, "owners = [{}]", list.join(", "));
            toml.push_str("inherit = false\n");
        }
        tables += 1;
    }
    notes.sort_by_key(|n| n.line);
    notes.push(Note {
        line: None,
        message: "Patterns now match without regard to letter case.".to_owned(),
    });
    notes.push(Note {
        line: None,
        message: "Each touched area needs its own approval; GitHub asked one code owner per file, so a change across several areas may need more people.".to_owned(),
    });
    notes.push(Note {
        line: None,
        message: "Files no line matches need no code owner on GitHub; where branch protection requires owners, Slath asks a maintainer for them.".to_owned(),
    });
    Conversion {
        toml,
        notes,
        tables,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owners::{Resolved, Rules};
    use crate::secret_scan::glob_match;

    const FIXTURE: &str = "# Owners\n\
        *       @alice\n\
        *.js    @acme/web # front end\n\
        /docs/  @carol\n\
        apps/   @dave\n\
        docs/*.md @erin@example.org\n\
        /build/logs/ @ghost\n\
        src/[ab].rs @alice\n\
        /config\n";

    fn known(n: &str) -> bool {
        matches!(n, "alice" | "acme/web" | "carol" | "dave")
    }

    #[test]
    fn lines_and_patterns_read_as_github_does() {
        let lines = parse(FIXTURE);
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[1].owners, ["acme/web"]);
        assert_eq!(lines[7].owners, Vec::<String>::new());
        assert_eq!(globs("*").unwrap(), ["**"]);
        assert_eq!(globs("*.js").unwrap(), ["**/*.js"]);
        assert_eq!(globs("/docs/").unwrap(), ["docs/**"]);
        assert_eq!(globs("apps/").unwrap(), ["**/apps/**"]);
        assert_eq!(globs("docs/*.md").unwrap(), ["docs/*.md"]);
        assert_eq!(globs("/config").unwrap(), ["config", "config/**"]);
        assert_eq!(
            globs("Makefile").unwrap(),
            ["**/Makefile", "**/Makefile/**"]
        );
        assert_eq!(globs("docs/**").unwrap(), ["docs/**"]);
        assert!(globs("src/[ab].rs").is_err());
    }

    /// GitHub's owners of `path`: the last line whose pattern matches.
    fn github(lines: &[Line], path: &str) -> Option<Vec<String>> {
        lines
            .iter()
            .rev()
            .find(|l| {
                globs(&l.pattern).is_ok_and(|g| {
                    g.iter().any(|g| {
                        glob_match(
                            g.to_ascii_lowercase().as_bytes(),
                            path.to_ascii_lowercase().as_bytes(),
                        )
                    })
                })
            })
            .map(|l| l.owners.iter().filter(|o| known(o)).cloned().collect())
    }

    #[test]
    fn the_owner_files_ask_for_the_owners_the_report_states() {
        let lines = parse(FIXTURE);
        let c = convert(&lines, &known);
        let rules = Rules::from_files([("OWNERS.toml", Some(c.toml.as_str()))]);
        assert_eq!(rules.errors().count(), 0, "{}", c.toml);
        for path in [
            "README.md",
            "web/app.js",
            "docs/guide.md",
            "docs/img/a.png",
            "x/apps/y.txt",
            "apps/z.js",
            "build/logs/out.txt",
            "config",
            "config/a.yml",
            "src/a.rs",
        ] {
            let ours = match rules.resolve(path, &[], false) {
                Resolved::Owned(a) => Some(a.owners),
                Resolved::Excluded => Some(Vec::new()),
                Resolved::Unowned => None,
                Resolved::Broken { message, .. } => panic!("{message}"),
            };
            assert_eq!(ours, github(&lines, path), "{path}");
        }
        // Every line that doesn't convert exactly is reported.
        let lines_noted: Vec<usize> = c.notes.iter().filter_map(|n| n.line).collect();
        assert_eq!(lines_noted, [6, 6, 7, 7, 8]);
        assert!(
            c.notes
                .iter()
                .any(|n| n.message.contains("erin@example.org"))
        );
        assert!(c.notes.iter().any(|n| n.message.contains("ghost")));
        assert!(
            c.notes
                .iter()
                .any(|n| n.message.contains("/build/logs/ has no owner left"))
        );
        assert!(
            c.notes
                .iter()
                .any(|n| n.message.contains("src/[ab].rs uses character ranges"))
        );
        assert_eq!(c.tables, 7);
    }
}
