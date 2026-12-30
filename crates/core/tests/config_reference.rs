// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page on the configuration names every setting, and its defaults are
//! the ones in the code.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use slath_core::config::Config;

const REQUIRED: &str = "[server]\npublic_url = \"https://git.example.org\"\n[storage]\n";

/// The settings on the page and what it says about their defaults, by section.
fn documented() -> BTreeMap<String, BTreeMap<String, String>> {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/admin/configuration.md");
    let page = std::fs::read_to_string(page).unwrap();
    let mut sections = BTreeMap::<String, BTreeMap<String, String>>::new();
    let mut section = None;
    for line in page.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let name = heading
                .strip_prefix("`[")
                .and_then(|h| h.strip_suffix("]`"));
            section = name.map(str::to_owned);
        } else if let (Some(section), Some(row)) = (&section, line.strip_prefix("| `")) {
            let (key, rest) = row.split_once("` | ").unwrap();
            let (_, default) = rest.trim_end_matches(" |").rsplit_once(" | ").unwrap();
            let settings = sections.entry(section.clone()).or_default();
            let before = settings.insert(key.to_owned(), default.to_owned());
            assert!(before.is_none(), "{section}.{key} is there twice");
        }
    }
    sections
}

/// The names that a section accepts, or those of the sections: the error
/// about an unknown name lists them.
fn accepted(section: Option<&str>) -> BTreeSet<String> {
    let text = match section {
        None => format!("{REQUIRED}[unknown]\n"),
        Some("server" | "storage") => REQUIRED.replace(
            &format!("[{}]\n", section.unwrap()),
            &format!("[{}]\nunknown = 1\n", section.unwrap()),
        ),
        Some(name) => format!("{REQUIRED}[{name}]\nunknown = 1\n"),
    };
    let error = toml::from_str::<Config>(&text).unwrap_err().to_string();
    let (_, names) = error
        .split_once("unknown field `unknown`, expected ")
        .unwrap();
    names
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_setting_is_on_the_page() {
    let page = documented();
    assert_eq!(
        page.keys().cloned().collect::<BTreeSet<_>>(),
        accepted(None)
    );
    for (section, settings) in &page {
        let on_page: BTreeSet<_> = settings.keys().cloned().collect();
        let wrong: Vec<_> = on_page
            .symmetric_difference(&accepted(Some(section)))
            .cloned()
            .collect();
        assert!(
            wrong.is_empty(),
            "[{section}]: only on the page or only in the code: {wrong:?}"
        );
    }
}

#[test]
fn the_defaults_on_the_page_are_those_of_the_code() {
    let mut text = String::new();
    for (section, settings) in documented() {
        writeln!(text, "[{section}]").unwrap();
        for (key, default) in settings {
            match default.trim_matches('`') {
                "required" => text.push_str("public_url = \"https://git.example.org\"\n"),
                "none" => {}
                value => {
                    assert_ne!(value, default, "{section}.{key}: a default has backticks");
                    writeln!(text, "{key} = {value}").unwrap();
                }
            }
        }
    }
    let from_page = toml::from_str::<Config>(&text).unwrap();
    let from_code = toml::from_str::<Config>(REQUIRED).unwrap();
    let (from_page, from_code) = (format!("{from_page:#?}"), format!("{from_code:#?}"));
    let wrong: Vec<_> = from_page
        .lines()
        .zip(from_code.lines())
        .filter(|(page, code)| page != code)
        .collect();
    assert!(wrong.is_empty(), "the page and the code differ: {wrong:#?}");
    assert_eq!(from_page, from_code);
}

#[test]
fn a_setting_without_a_default_says_so() {
    // Set to nothing, these would mean something else than the page says.
    let unset: Vec<String> = documented()
        .into_iter()
        .flat_map(|(section, settings)| {
            let unset = settings
                .into_iter()
                .filter(|(_, default)| default == "none");
            unset
                .map(move |(key, _)| format!("{section}.{key}"))
                .collect::<Vec<_>>()
        })
        .collect();
    let expected = [
        "backup.schedule",
        "database.url",
        "database.url_file",
        "secrets.master_key_file",
        "server.robots_file",
        "smtp.password_file",
        "storage.socket_group",
    ];
    assert_eq!(unset, expected);
}
