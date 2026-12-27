// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the context `slath` says beyond `github`.

use slath_workflow::expr::{Object, Value};

/// What only Slath knows of a run. `without_change`: it runs on the code
/// before the change, with only the change's tests. `changed_tests` are the
/// files of the merge request that look like tests and that it adds or
/// changes.
pub fn own<T: AsRef<str>>(without_change: bool, changed_tests: &[T]) -> Object {
    let tests = changed_tests.iter().map(|path| path.as_ref().into());
    [
        ("without_change", without_change.into()),
        ("changed_tests", tests.collect::<Vec<Value>>().into()),
    ]
    .into_iter()
    .collect()
}

/// The context `slath`: another name for `github`, with Slath's own.
pub fn slath(github: &Object, own: &Object) -> Object {
    let mut slath = Object::clone(github);
    for (name, value) in own.iter() {
        slath.insert(name, value.clone());
    }
    slath
}
