// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a required status context applies to: projects, path classes, and
//! globs. A context with an entry is required only when what would land
//! changes a path the entry names, so a monorepo's `ci/web` doesn't hold up
//! a change to the docs. Names the default branch doesn't define keep the
//! context required: a rule must not stop applying because a file broke.

use serde::{Deserialize, Serialize};

use crate::path_classes::{self, PathClasses};
use crate::projects::Projects;
use crate::secret_scan::glob_match;
use crate::sensitive_paths;

/// Most names and globs one context's entry may list.
pub const MAX_TARGETS: usize = 20;

/// What a required context applies to; empty: always.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliesTo {
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub classes: Vec<String>,
    /// Globs of the sensitive-path syntax.
    #[serde(default)]
    pub paths: Vec<String>,
}

/// Whether a required context must report on what would land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Required; with why, when it's required only because a name it lists
    /// isn't in effect on the default branch.
    Required(Option<String>),
    /// Not required, with why: "not required, as nothing in web changed".
    NotRequired(String),
}

/// A word of the form's `when` list: a project or class name, or a glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word<'a> {
    Name(&'a str),
    Glob(&'a str),
}

/// What `word` is: a name when it has the name syntax, else a glob.
#[must_use]
pub fn word(word: &str) -> Word<'_> {
    if path_classes::invalid_name(word).is_none() {
        Word::Name(word)
    } else {
        Word::Glob(word)
    }
}

fn push_new(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|x| x == item) {
        list.push(item.to_owned());
    }
}

/// "a", "a or b", "a, b, or c".
fn or(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

impl AppliesTo {
    /// Whether it lists nothing: the context is always required.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.projects.is_empty() && self.classes.is_empty() && self.paths.is_empty()
    }

    /// Adds what `other` lists (a context two rules require applies where
    /// either says).
    pub fn join(&mut self, other: &Self) {
        for p in &other.projects {
            push_new(&mut self.projects, p);
        }
        for c in &other.classes {
            push_new(&mut self.classes, c);
        }
        for g in &other.paths {
            push_new(&mut self.paths, g);
        }
    }

    /// Why it's refused, if it is: too many entries, a bad name, or a
    /// glob the sensitive-path syntax refuses.
    pub fn validate(&self) -> Result<(), String> {
        if self.projects.len() + self.classes.len() + self.paths.len() > MAX_TARGETS {
            return Err(format!(
                "List at most {MAX_TARGETS} projects, path classes, and globs."
            ));
        }
        for n in self.projects.iter().chain(&self.classes) {
            if let Some(why) = path_classes::invalid_name(n) {
                return Err(format!("The name “{n}” {why}."));
            }
        }
        for g in &self.paths {
            if let Some(why) = sensitive_paths::invalid_glob(g) {
                return Err(format!("The glob “{g}” {why}."));
            }
        }
        Ok(())
    }

    /// Its names and globs as the form writes them: projects, then classes
    /// not already named, then globs.
    #[must_use]
    pub fn words(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in self.projects.iter().chain(&self.classes).chain(&self.paths) {
            push_new(&mut out, n);
        }
        out
    }

    /// Whether the context is required when what would land changes
    /// `paths`, with the projects and classes of the default branch.
    #[must_use]
    pub fn decide<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a [u8]>,
        classes: &PathClasses,
        projects: &Projects,
    ) -> Decision {
        if self.is_empty() {
            return Decision::Required(None);
        }
        for p in &self.projects {
            if projects.get(p).is_none() {
                return Decision::Required(Some(format!(
                    "project {p} isn't defined on the default branch"
                )));
            }
        }
        for c in &self.classes {
            if classes.is_broken(c) {
                return Decision::Required(Some(format!(
                    "path class {c} has errors in .slath/paths.toml on the default branch"
                )));
            }
            if classes.get(c).is_none() {
                return Decision::Required(Some(format!(
                    "path class {c} isn't defined on the default branch"
                )));
            }
        }
        let globs: Vec<String> = self.paths.iter().map(|g| g.to_ascii_lowercase()).collect();
        let touches = |path: &[u8]| {
            let lower = path.to_ascii_lowercase();
            self.projects
                .iter()
                .filter_map(|p| projects.get(p))
                .any(|p| p.contains(path))
                || self
                    .classes
                    .iter()
                    .filter_map(|c| classes.get(c))
                    .any(|c| c.matches(path))
                || globs.iter().any(|g| glob_match(g.as_bytes(), &lower))
        };
        if paths.into_iter().any(touches) {
            Decision::Required(None)
        } else {
            Decision::NotRequired(format!(
                "not required, as nothing in {} changed",
                or(&self.words())
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::Tree;
    use proptest::prelude::*;

    fn classes() -> PathClasses {
        PathClasses::parse(Some(
            "[migration]\npaths = [\"migrations/**\"]\n\n[web]\npaths = [\"web/**\"]\n\n[broken]\npaths = 3\n",
        ))
    }

    fn projects() -> Projects {
        Projects::build(
            Some("detect = []\n[web]\nroot = \"apps/web\"\n[api]\nroot = \"apps/api\"\n"),
            &Tree::default(),
        )
    }

    fn entry(projects: &[&str], classes: &[&str], paths: &[&str]) -> AppliesTo {
        let own = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect();
        AppliesTo {
            projects: own(projects),
            classes: own(classes),
            paths: own(paths),
        }
    }

    fn decide(a: &AppliesTo, paths: &[&str]) -> Decision {
        a.decide(paths.iter().map(|p| p.as_bytes()), &classes(), &projects())
    }

    #[test]
    fn empty_is_always_required() {
        assert_eq!(decide(&AppliesTo::default(), &[]), Decision::Required(None));
    }

    #[test]
    fn required_when_a_path_touches_the_entry() {
        let a = entry(&["web"], &["migration"], &["docs/**"]);
        for p in [
            "apps/web/a.ts",
            "Apps/Web/a.ts",
            "migrations/1.sql",
            "DOCS/x.md",
        ] {
            assert_eq!(
                decide(&a, &["README.md", p]),
                Decision::Required(None),
                "{p}"
            );
        }
        assert_eq!(
            decide(&a, &["apps/api/main.go", "apps/website/a.ts"]),
            Decision::NotRequired(
                "not required, as nothing in web, migration, or docs/** changed".to_owned()
            )
        );
        assert_eq!(
            decide(&entry(&["web"], &[], &[]), &[]),
            Decision::NotRequired("not required, as nothing in web changed".to_owned())
        );
        assert_eq!(
            decide(&entry(&["web"], &["web"], &["x/*"]), &[]),
            Decision::NotRequired("not required, as nothing in web or x/* changed".to_owned()),
            "a name that is both a project and a class is named once"
        );
    }

    #[test]
    fn names_out_of_effect_keep_it_required() {
        assert_eq!(
            decide(&entry(&["mobile"], &[], &[]), &["README.md"]),
            Decision::Required(Some(
                "project mobile isn't defined on the default branch".to_owned()
            ))
        );
        assert_eq!(
            decide(&entry(&[], &["broken"], &[]), &[]),
            Decision::Required(Some(
                "path class broken has errors in .slath/paths.toml on the default branch"
                    .to_owned()
            ))
        );
        assert_eq!(
            decide(&entry(&[], &["auth"], &[]), &[]),
            Decision::Required(Some(
                "path class auth isn't defined on the default branch".to_owned()
            ))
        );
    }

    #[test]
    fn validation() {
        assert!(entry(&["web"], &["ci"], &["docs/**"]).validate().is_ok());
        assert!(entry(&["Web"], &[], &[]).validate().is_err());
        assert!(entry(&[], &[], &["/docs"]).validate().is_err());
        let many: Vec<String> = (0..=MAX_TARGETS).map(|i| format!("p{i}")).collect();
        assert!(
            AppliesTo {
                projects: many,
                ..AppliesTo::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn words_and_joins() {
        assert_eq!(word("web"), Word::Name("web"));
        assert_eq!(word("docs/**"), Word::Glob("docs/**"));
        assert_eq!(word("Makefile"), Word::Glob("Makefile"));
        let mut a = entry(&["web"], &[], &["docs/**"]);
        a.join(&entry(&["web", "api"], &["ci"], &[]));
        assert_eq!(a, entry(&["web", "api"], &["ci"], &["docs/**"]));
        assert_eq!(a.words(), vec!["web", "api", "ci", "docs/**"]);
    }

    fn path() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "apps/web/a.ts",
            "apps/web/sub/b.ts",
            "apps/api/main.go",
            "apps/website/x",
            "migrations/0001.sql",
            "docs/guide.md",
            "README.md",
            "web/a",
        ])
        .prop_map(str::to_owned)
    }

    proptest! {
        /// The decision is the specification's: required exactly when the
        /// entry is empty or a changed path is in a listed project, in a
        /// listed class, or matches a listed glob; the order of the paths
        /// doesn't matter.
        #[test]
        fn decision_matches_the_rule(
            paths in prop::collection::vec(path(), 0..6),
            web in any::<bool>(),
            migration in any::<bool>(),
            docs in any::<bool>(),
        ) {
            let a = AppliesTo {
                projects: if web { vec!["web".into()] } else { vec![] },
                classes: if migration { vec!["migration".into()] } else { vec![] },
                paths: if docs { vec!["docs/**".into()] } else { vec![] },
            };
            let expected = a.is_empty()
                || paths.iter().any(|p| {
                    (web && p.starts_with("apps/web/"))
                        || (migration && p.starts_with("migrations/"))
                        || (docs && p.starts_with("docs/"))
                });
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            let got = decide(&a, &refs);
            prop_assert_eq!(matches!(got, Decision::Required(_)), expected);
            let mut rev = refs.clone();
            rev.reverse();
            prop_assert_eq!(decide(&a, &rev), got);
        }
    }
}
