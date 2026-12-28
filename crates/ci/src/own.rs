// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the context `slath` says beyond `github`.

use std::collections::BTreeSet;

use slath_core::path_classes::PathClasses;
use slath_core::projects::Projects;
use slath_workflow::expr::{Object, Value};

/// The projects and path classes that a change touches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Affected {
    pub projects: Vec<String>,
    pub classes: Vec<String>,
    /// How many paths differ. None if nobody can tell: then the lists have
    /// all there are, or a job would be left out that's needed.
    pub paths: Option<usize>,
}

impl Affected {
    /// What these changed paths touch. None of them counts all as touched.
    pub fn new(projects: &Projects, classes: &PathClasses, changed: Option<&[String]>) -> Self {
        let (mut in_projects, mut in_classes) = (BTreeSet::new(), BTreeSet::new());
        if let Some(paths) = changed {
            for path in paths {
                in_projects.extend(projects.of(path.as_bytes()));
                in_classes.extend(classes.of(path.as_bytes()));
            }
        } else {
            in_projects.extend(projects.projects().iter().map(|p| p.name.as_str()));
            in_classes.extend(classes.classes().iter().map(|c| c.name.as_str()));
        }
        let names = |of: BTreeSet<&str>| of.into_iter().map(str::to_owned).collect();
        Self {
            projects: names(in_projects),
            classes: names(in_classes),
            paths: changed.map(<[String]>::len),
        }
    }

    fn context(&self) -> Object {
        let names = |names: &[String]| -> Value {
            let names = names.iter().map(|name| name.as_str().into());
            names.collect::<Vec<Value>>().into()
        };
        let paths = self.paths.unwrap_or_default();
        [
            ("projects", names(&self.projects)),
            ("classes", names(&self.classes)),
            (
                "paths_count",
                f64::from(u32::try_from(paths).unwrap_or(u32::MAX)).into(),
            ),
            ("known", self.paths.is_some().into()),
        ]
        .into_iter()
        .collect()
    }
}

/// What only Slath knows of a run. `without_change`: it runs on the code
/// before the change, with only the change's tests. `changed_tests` are the
/// files of the merge request that look like tests and that it adds or
/// changes. `affected` is None if no workflow asks for it.
pub fn own<T: AsRef<str>>(
    without_change: bool,
    changed_tests: &[T],
    affected: Option<&Affected>,
) -> Object {
    let tests = changed_tests.iter().map(|path| path.as_ref().into());
    let mut own: Object = [
        ("without_change", without_change.into()),
        ("changed_tests", tests.collect::<Vec<Value>>().into()),
    ]
    .into_iter()
    .collect();
    if let Some(affected) = affected {
        own.insert("affected", affected.context().into());
    }
    own
}

/// The context `slath`: another name for `github`, with Slath's own.
pub fn slath(github: &Object, own: &Object) -> Object {
    let mut slath = Object::clone(github);
    for (name, value) in own.iter() {
        slath.insert(name, value.clone());
    }
    slath
}
