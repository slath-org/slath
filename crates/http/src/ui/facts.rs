// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Facts panel of a merge request's and a change's page: the size of
//! the diff, then one entry for each fact that applies, and nothing for
//! those that don't.

use slath_core::path_classes::AGENT_CONFIG;
use slath_service::facts::Facts;

/// Items shown before the rest folds ("and N more"), as everywhere a
/// short list stands in a small space. The rest folds only when it's at
/// least two items: "and 1 more" would take the place of the item it hides.
const SHOWN: usize = 5;

/// One item of a fact: a path, what about it, or both.
pub struct Item {
    pub path: Option<String>,
    pub note: Option<String>,
    /// A path class's description: the repository's text, shown below,
    /// with hidden characters revealed.
    pub description: Option<String>,
    /// A project's name, which links to its page.
    pub project: Option<String>,
}

fn path(p: &str) -> Item {
    Item {
        path: Some(p.to_owned()),
        note: None,
        description: None,
        project: None,
    }
}

fn about(p: &str, note: String) -> Item {
    Item {
        path: Some(p.to_owned()),
        note: Some(note),
        description: None,
        project: None,
    }
}

/// One fact that applies.
pub struct Row {
    pub label: &'static str,
    pub items: Vec<Item>,
}

impl Row {
    /// Where the list folds: all of it when at most one item would fold.
    fn cut(&self) -> usize {
        if self.items.len() <= SHOWN + 1 {
            self.items.len()
        } else {
            SHOWN
        }
    }

    pub fn shown(&self) -> &[Item] {
        &self.items[..self.cut()]
    }

    pub fn rest(&self) -> &[Item] {
        &self.items[self.cut()..]
    }

    pub fn more_label(&self) -> String {
        format!("and {} more", self.rest().len())
    }
}

/// The panel.
pub struct Panel {
    /// "3 files, +40 −2".
    pub size: String,
    pub rows: Vec<Row>,
}

/// What a mode change means, in words.
fn mode_note(old: Option<&str>, new: &str) -> String {
    match (old, new) {
        (None, "100755") => "new executable file".to_owned(),
        (None, "120000") => "new symbolic link".to_owned(),
        (Some("100644"), "100755") => "now executable".to_owned(),
        (Some("100755"), "100644") => "no longer executable".to_owned(),
        (Some(_), "120000") => "now a symbolic link".to_owned(),
        (Some("120000"), _) => "no longer a symbolic link".to_owned(),
        (Some(o), n) => format!("mode {o} to {n}"),
        (None, n) => format!("new file with mode {n}"),
    }
}

fn version(name: &str, v: &str) -> String {
    if v.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {v}")
    }
}

/// The panel for `f`.
#[must_use]
pub fn panel(f: &Facts) -> Panel {
    let s = &f.size;
    let size = format!(
        "{} {}, +{} −{}",
        s.files,
        if s.files == 1 { "file" } else { "files" },
        s.additions,
        s.deletions
    );
    let mut rows = Vec::new();
    let mut row = |label, items: Vec<Item>| {
        if !items.is_empty() {
            rows.push(Row { label, items });
        }
    };
    let paths = |v: &[String]| v.iter().map(|p| path(p)).collect::<Vec<_>>();
    // An approved plan's paths are the order's scope from then on.
    row(
        if f.scope_source == Some("plan") {
            "Outside the approved plan"
        } else {
            "Outside the work order’s scope"
        },
        paths(f.outside_scope.as_deref().unwrap_or_default()),
    );
    // Agents get instruction files from the target branch, so changes to
    // them apply once merged. Configuration counts as soon as somebody
    // opens the checkout. Both are sensitive paths too; their own lines
    // say so once, and the sensitive and class lines leave them out.
    let class = |name| f.classes.iter().find(move |c| c.class == name);
    let (instructions, config) = (class("instructions"), class(AGENT_CONFIG));
    let own = instructions.into_iter().chain(config);
    let has_own_line = |p: &String| own.clone().any(|c| c.paths.contains(p));
    row(
        "Sensitive paths",
        f.sensitive_paths
            .iter()
            .filter(|p| !has_own_line(p))
            .map(|p| path(p))
            .collect(),
    );
    row(
        "Agent instructions, used after merge",
        instructions.map(|c| paths(&c.paths)).unwrap_or_default(),
    );
    row(
        "Agent configuration, can run code when opened",
        config.map(|c| paths(&c.paths)).unwrap_or_default(),
    );
    row(
        "Path classes",
        f.classes
            .iter()
            .filter(|c| c.class != "instructions" && c.class != AGENT_CONFIG)
            .map(|c| Item {
                path: None,
                note: Some(match c.paths.as_slice() {
                    [one] => format!("{} ({one})", c.class),
                    many => format!("{} ({} files)", c.class, many.len()),
                }),
                description: c
                    .description
                    .as_deref()
                    .map(|d| slath_markup::reveal_hidden(d).into_owned()),
                project: None,
            })
            .collect(),
    );
    row(
        "Projects",
        f.projects
            .iter()
            .map(|p| Item {
                path: None,
                note: Some(match p.paths.as_slice() {
                    [_] => "(1 file)".to_owned(),
                    many => format!("({} files)", many.len()),
                }),
                description: None,
                project: Some(p.project.clone()),
            })
            .collect(),
    );
    let mut deps = Vec::new();
    for d in &f.dependencies {
        let c = &d.changes;
        if !d.packages {
            deps.push(about(&d.path, "changed".to_owned()));
        } else if c.is_empty() {
            deps.push(about(&d.path, "no package changes".to_owned()));
        }
        for p in &c.added {
            deps.push(about(
                &d.path,
                format!("added {}", version(&p.name, &p.version)),
            ));
        }
        for u in &c.updated {
            deps.push(about(
                &d.path,
                format!("updated {} {} to {}", u.name, u.from, u.to),
            ));
        }
        for p in &c.removed {
            deps.push(about(
                &d.path,
                format!("removed {}", version(&p.name, &p.version)),
            ));
        }
    }
    row("Dependencies", deps);
    row("Deleted tests", paths(&f.deleted_tests));
    row("Added binaries", paths(&f.added_binaries));
    row(
        "Mode changes",
        f.mode_changes
            .iter()
            .map(|m| about(&m.path, mode_note(m.old_mode.as_deref(), &m.new_mode)))
            .collect(),
    );
    row(
        "Hidden characters",
        f.hidden_characters
            .iter()
            .map(|h| {
                let mut note = format!("line {}: {}", h.line, h.code_points.join(", "));
                if h.instructions {
                    note.push_str(", in agent instructions");
                }
                about(&h.path, note)
            })
            .collect(),
    );
    row(
        "Possible secrets",
        f.secrets
            .iter()
            .map(|x| about(&x.path, format!("line {}: {}", x.line, x.description)))
            .collect(),
    );
    row(
        "Signed off by a bot",
        f.bot_sign_offs
            .iter()
            .map(|x| Item {
                path: None,
                note: Some(format!(
                    "{}: {}",
                    x.commit.get(..8).unwrap_or(&x.commit),
                    x.bot
                )),
                description: None,
                project: None,
            })
            .collect(),
    );
    row(
        "Owner files",
        f.owner_files
            .iter()
            .map(|x| {
                let level = if x.level == "error" {
                    "error"
                } else {
                    "warning"
                };
                about(&x.path, format!("{level}: {}", x.message))
            })
            .collect(),
    );
    row(
        "Not computed exactly",
        f.incomplete
            .iter()
            .map(|n| Item {
                path: None,
                note: Some(n.clone()),
                description: None,
                project: None,
            })
            .collect(),
    );
    Panel { size, rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_facts_that_apply_show() {
        let mut f = Facts::default();
        f.size.files = 1;
        f.size.additions = 2;
        let p = panel(&f);
        assert_eq!(p.size, "1 file, +2 −0");
        assert!(p.rows.is_empty());
        f.outside_scope = Some(Vec::new());
        f.deleted_tests = (0..8).map(|i| format!("t{i}")).collect();
        let p = panel(&f);
        assert_eq!(p.rows.len(), 1);
        assert_eq!(p.rows[0].label, "Deleted tests");
        assert_eq!(p.rows[0].shown().len(), 5);
        assert_eq!(p.rows[0].more_label(), "and 3 more");
        // One more item shows instead of folding alone.
        f.deleted_tests.truncate(6);
        let p = panel(&f);
        assert_eq!((p.rows[0].shown().len(), p.rows[0].rest().len()), (6, 0));
    }

    #[test]
    fn files_outside_an_approved_plan_say_so() {
        let mut f = Facts {
            outside_scope: Some(vec!["README.md".into()]),
            scope_source: Some("order"),
            ..Facts::default()
        };
        assert_eq!(panel(&f).rows[0].label, "Outside the work order’s scope");
        f.scope_source = Some("plan");
        assert_eq!(panel(&f).rows[0].label, "Outside the approved plan");
    }

    #[test]
    fn projects_link_their_pages_and_count_files() {
        let f = Facts {
            projects: vec![
                slath_service::facts::ProjectFact {
                    project: "api".into(),
                    paths: vec!["apps/api/main.go".into()],
                },
                slath_service::facts::ProjectFact {
                    project: "web".into(),
                    paths: vec!["apps/web/a.ts".into(), "apps/web/b.ts".into()],
                },
            ],
            ..Facts::default()
        };
        let p = panel(&f);
        assert_eq!(p.rows[0].label, "Projects");
        let items: Vec<_> = p.rows[0]
            .items
            .iter()
            .map(|i| (i.project.as_deref(), i.note.as_deref()))
            .collect();
        assert_eq!(
            items,
            [
                (Some("api"), Some("(1 file)")),
                (Some("web"), Some("(2 files)"))
            ]
        );
    }

    #[test]
    fn path_classes_name_their_file_or_count() {
        let f = Facts {
            classes: vec![
                slath_service::facts::ClassFact {
                    class: "ci".into(),
                    paths: vec![".github/workflows/a.yml".into()],
                    description: None,
                },
                slath_service::facts::ClassFact {
                    class: "migration".into(),
                    paths: vec!["m/1.sql".into(), "m/2.sql".into()],
                    description: Some("Two\u{200b} releases.".into()),
                },
            ],
            ..Facts::default()
        };
        let p = panel(&f);
        assert_eq!(p.rows[0].label, "Path classes");
        let notes: Vec<_> = p.rows[0]
            .items
            .iter()
            .filter_map(|i| i.note.as_deref())
            .collect();
        assert_eq!(
            notes,
            ["ci (.github/workflows/a.yml)", "migration (2 files)"]
        );
        // The description goes with its class, its hidden characters
        // revealed.
        assert_eq!(p.rows[0].items[0].description, None);
        let d = p.rows[0].items[1].description.as_deref().unwrap();
        assert!(
            d.starts_with("Two") && d.ends_with(" releases.") && !d.contains('\u{200b}'),
            "{d}"
        );
    }

    #[test]
    fn files_of_agents_have_lines_of_their_own() {
        let f = Facts {
            sensitive_paths: vec![
                "AGENTS.md".into(),
                ".mcp.json".into(),
                ".slath/paths.toml".into(),
            ],
            classes: vec![
                slath_service::facts::ClassFact {
                    class: "agent-config".into(),
                    paths: vec![".mcp.json".into()],
                    description: None,
                },
                slath_service::facts::ClassFact {
                    class: "instructions".into(),
                    paths: vec!["AGENTS.md".into()],
                    description: None,
                },
                slath_service::facts::ClassFact {
                    class: "ci".into(),
                    paths: vec![".github/workflows/a.yml".into()],
                    description: None,
                },
            ],
            ..Facts::default()
        };
        let p = panel(&f);
        let rows: Vec<_> = p
            .rows
            .iter()
            .map(|r| {
                let items: Vec<_> = r
                    .items
                    .iter()
                    .map(|i| {
                        i.path
                            .clone()
                            .or_else(|| i.note.clone())
                            .unwrap_or_default()
                    })
                    .collect();
                (r.label, items)
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("Sensitive paths", vec![".slath/paths.toml".to_owned()]),
                (
                    "Agent instructions, used after merge",
                    vec!["AGENTS.md".to_owned()]
                ),
                (
                    "Agent configuration, can run code when opened",
                    vec![".mcp.json".to_owned()]
                ),
                (
                    "Path classes",
                    vec!["ci (.github/workflows/a.yml)".to_owned()]
                ),
            ]
        );
    }

    #[test]
    fn hidden_characters_name_line_and_code_points() {
        let f = Facts {
            hidden_characters: vec![
                slath_service::facts::HiddenFact {
                    path: "AGENTS.md".into(),
                    line: 3,
                    code_points: vec!["U+202E".into(), "U+200B".into()],
                    instructions: true,
                },
                slath_service::facts::HiddenFact {
                    path: "src/a.rs".into(),
                    line: 9,
                    code_points: vec!["U+E0068".into()],
                    instructions: false,
                },
            ],
            ..Facts::default()
        };
        let p = panel(&f);
        assert_eq!(p.rows[0].label, "Hidden characters");
        let notes: Vec<_> = p.rows[0]
            .items
            .iter()
            .filter_map(|i| i.note.as_deref())
            .collect();
        assert_eq!(
            notes,
            [
                "line 3: U+202E, U+200B, in agent instructions",
                "line 9: U+E0068"
            ]
        );
    }

    #[test]
    fn modes_in_words() {
        assert_eq!(mode_note(Some("100644"), "100755"), "now executable");
        assert_eq!(mode_note(Some("100755"), "100644"), "no longer executable");
        assert_eq!(mode_note(None, "120000"), "new symbolic link");
        assert_eq!(mode_note(Some("100644"), "120000"), "now a symbolic link");
    }
}
