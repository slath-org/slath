// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lanes of a merge queue: one per project of a repository. Changes that
//! share none can be tested and land independently.
//!
//! This is only the plan of what waits for what. Whether two results really
//! differ in nothing that matters is seen from their trees.

use std::collections::BTreeSet;

use crate::projects::Projects;

/// The lanes that one change is in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lanes {
    /// It touches something that belongs to no project, or nobody can tell
    /// what it touches: it's in every lane.
    pub all: bool,
    /// The projects that it touches, by name.
    pub projects: BTreeSet<String>,
    /// What a build tool says that it affects, if that counts.
    pub targets: BTreeSet<String>,
}

impl Lanes {
    /// In every lane.
    #[must_use]
    pub fn all() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }

    /// The lanes of a change to files in these folders (`""` is the
    /// repository's root); `None` if they aren't known.
    #[must_use]
    pub fn of(projects: &Projects, folders: Option<&[String]>) -> Self {
        let Some(folders) = folders else {
            return Self::all();
        };
        let mut lanes = Self::default();
        for folder in folders {
            let of = projects.of_folder(folder);
            lanes.all |= of.is_empty();
            lanes.projects.extend(of.into_iter().map(str::to_owned));
        }
        lanes
    }

    /// Whether they share a lane, so that one has to be tested with the
    /// other.
    #[must_use]
    pub fn meet(&self, other: &Self) -> bool {
        self.all
            || other.all
            || !self.projects.is_disjoint(&other.projects)
            || !self.targets.is_disjoint(&other.targets)
    }

    /// Whether a path that differs between what was tested for this change
    /// and what lands can't matter to it: it belongs to projects, and none of
    /// them is this change's.
    #[must_use]
    pub fn allow(&self, projects: &Projects, path: &[u8]) -> bool {
        let of = projects.of(path);
        !self.all && !of.is_empty() && !of.iter().any(|name| self.projects.contains(*name))
    }
}

/// What waits for what in a queue that's read from the first entry to the
/// last.
#[derive(Debug, Clone, Default)]
pub struct Line {
    /// The entries so far that others wait for, with what they wait for.
    before: Vec<(usize, Lanes, BTreeSet<usize>)>,
}

impl Line {
    /// The entries that one with these lanes waits for: the earlier ones
    /// that it meets, and those that they wait for. First to last.
    #[must_use]
    pub fn ahead_of(&self, lanes: &Lanes) -> BTreeSet<usize> {
        let mut ahead = BTreeSet::new();
        for (at, other, theirs) in &self.before {
            if other.meet(lanes) {
                ahead.insert(*at);
                ahead.extend(theirs);
            }
        }
        ahead
    }

    /// Has the entries behind this one wait for it, if they meet it. One
    /// that nobody should wait for is left out.
    pub fn push(&mut self, at: usize, lanes: Lanes, ahead: BTreeSet<usize>) {
        self.before.push((at, lanes, ahead));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::Tree;

    fn projects() -> Projects {
        let file = "[web]\nroot = \"apps/web\"\n[admin]\nroot = \"apps/web/admin\"\n\
                    [api]\nroot = \"services/api\"\n[docs]\nroot = \"docs\"\n";
        Projects::build(Some(file), &Tree::default())
    }

    fn lanes(folders: &[&str]) -> Lanes {
        let folders: Vec<String> = folders.iter().map(|&f| f.to_owned()).collect();
        Lanes::of(&projects(), Some(&folders))
    }

    fn names(lanes: &Lanes) -> Vec<&str> {
        lanes.projects.iter().map(String::as_str).collect()
    }

    #[test]
    fn conf_review_29_a_change_is_in_the_lanes_of_its_projects() {
        let web = lanes(&["apps/web/src", "Apps/Web"]);
        assert_eq!((names(&web), web.all), (vec!["web"], false));
        // What's inside another project is in both.
        assert_eq!(names(&lanes(&["apps/web/admin"])), ["admin", "web"]);
        assert_eq!(names(&lanes(&["docs", "services/api/x"])), ["api", "docs"]);
        // A folder that only starts like one, one above, and the root.
        for outside in ["apps/website", "apps", ""] {
            let lanes = lanes(&["docs", outside]);
            assert!(lanes.all, "{outside}");
        }
        assert!(Lanes::of(&projects(), None).all);
        assert!(Lanes::of(&Projects::default(), Some(&["docs".into()])).all);
        // A change without files is in no lane, and meets only those in all.
        let none = lanes(&[]);
        assert!(!none.meet(&web) && none.meet(&Lanes::all()));
    }

    #[test]
    fn conf_review_29_targets_only_make_changes_meet() {
        let with = |folder, targets: &[&str]| Lanes {
            targets: targets.iter().map(|&t| t.to_owned()).collect(),
            ..lanes(&[folder])
        };
        let (web, api) = (
            with("apps/web", &["//w", "//e2e"]),
            with("services/api", &["//a"]),
        );
        assert!(!web.meet(&api));
        assert!(web.meet(&with("services/api", &["//e2e"])));
        // Different targets don't part what's in one project.
        assert!(web.meet(&with("apps/web", &["//other"])));
    }

    #[test]
    fn conf_review_29_who_waits_for_whom() {
        let queue = [
            lanes(&["apps/web"]),     // 0
            lanes(&["services/api"]), // 1
            lanes(&["apps/web"]),     // 2: 0
            lanes(&["docs"]),         // 3
            // Meets 1 and 3 itself.
            lanes(&["services/api", "docs"]), // 4
            Lanes::all(),                     // 5
            lanes(&["docs"]),                 // 6: 5, and so all
        ];
        let mut line = Line::default();
        let mut waits = Vec::new();
        for (at, lanes) in queue.into_iter().enumerate() {
            let ahead = line.ahead_of(&lanes);
            waits.push(ahead.iter().copied().collect::<Vec<_>>());
            line.push(at, lanes, ahead);
        }
        let all: Vec<usize> = (0..6).collect();
        let expected: [&[usize]; 7] = [&[], &[], &[0], &[], &[1, 3], &all[..5], &all];
        assert_eq!(waits, expected);
    }

    #[test]
    fn conf_review_29_one_that_is_left_out_holds_up_nobody() {
        let mut line = Line::default();
        line.push(0, lanes(&["apps/web"]), BTreeSet::new());
        // 1 touches web and api, but can't be built, so 2 doesn't wait for
        // 0, which it met only through 1.
        assert!(line.ahead_of(&lanes(&["services/api"])).is_empty());
    }

    #[test]
    fn conf_review_29_only_other_projects_may_differ() {
        let (projects, web) = (projects(), lanes(&["apps/web"]));
        assert!(web.allow(&projects, b"docs/a.md"));
        for path in ["apps/web/a", "apps/web/admin/a", "README", "apps/a"] {
            assert!(!web.allow(&projects, path.as_bytes()), "{path}");
        }
        assert!(!Lanes::all().allow(&projects, b"docs/a.md"));
    }
}
