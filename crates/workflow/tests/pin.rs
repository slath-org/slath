// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath ci pin`: what it changes in a file.
#![allow(clippy::unwrap_used)]

use slath_workflow::{Movable, movable, pin};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn workflow(steps: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: x # one\n    steps:\n{steps}")
}

/// Pins `acme/…` at any version but `gone`.
fn pinned(steps: &str) -> (String, usize) {
    let fixed = pin(&workflow(steps), |action| {
        let known = action.repository.starts_with("acme/") && action.version != "gone";
        known.then(|| COMMIT.to_owned())
    });
    let start = workflow("");
    (
        fixed.text.strip_prefix(&start).unwrap().to_owned(),
        fixed.count,
    )
}

#[test]
fn conf_ci_07_pin_names_the_commit_and_notes_the_tag() {
    for (before, after) in [
        (
            "      - uses: acme/a@v4\n",
            "      - uses: acme/a@SHA # v4\n",
        ),
        (
            "      - uses: acme/a/sub/dir@v4  \r\n",
            "      - uses: acme/a/sub/dir@SHA # v4  \r\n",
        ),
        (
            "      - uses: 'acme/a@v4'\n",
            "      - uses: 'acme/a@SHA' # v4\n",
        ),
        (
            "      - uses: \"acme/a@release/1\"",
            "      - uses: \"acme/a@SHA\" # release/1",
        ),
        // A line that goes on, or has a comment, keeps what it has.
        (
            "      - uses: acme/a@v4 # why\n",
            "      - uses: acme/a@SHA # why\n",
        ),
        (
            "      - {uses: acme/a@v4, with: {v: v4}}\n",
            "      - {uses: acme/a@SHA, with: {v: v4}}\n",
        ),
        // Once in the file, twice in what it says.
        (
            "      - &s {uses: acme/a@v4}\n      - *s\n",
            "      - &s {uses: acme/a@SHA}\n      - *s\n",
        ),
    ] {
        let (text, count) = pinned(before);
        assert_eq!((text, count), (after.replace("SHA", COMMIT), 1));
    }
}

#[test]
fn conf_ci_07_pin_leaves_everything_else_alone() {
    let pinned_already = format!("      - uses: acme/a@{COMMIT}\n");
    for steps in [
        pinned_already.as_str(),
        "      - uses: actions/checkout@v4\n",
        "      - uses: ./acme/a@v4\n",
        "      - uses: docker://acme/a@v4\n",
        "      - uses: acme/a\n",
        "      - uses: other/a@v4\n",
        "      - uses: acme/a@gone\n",
        "      - run: 'uses: acme/a@v4'\n",
        "      - uses: [acme/a@v4\n",
    ] {
        assert_eq!(pinned(steps), (steps.to_owned(), 0));
    }
}

#[test]
fn actions_to_look_up_are_named_once() {
    let steps = "      - uses: acme/a@v4\n      - uses: acme/a/sub@v4\n      - uses: b/c@main\n\
                 \x20     - uses: -x/c@main\n      - uses: actions/cache@v4\n";
    let action = |repository: &str, version: &str| Movable {
        repository: repository.into(),
        version: version.into(),
    };
    let expected = [action("acme/a", "v4"), action("b/c", "main")];
    assert_eq!(movable(&workflow(steps)), expected);
}
