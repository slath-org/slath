// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What a step says with lines such as `::warning file=a.rs,line=3::text`.
//!
//! Anything that a step prints can be such a line, also text that a
//! stranger has written. So they can only change what the log looks like
//! and hide more of it. Setting outputs or variables takes a file, whose
//! path a stranger doesn't know.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Notice,
}

/// A finding that a step reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub level: Level,
    pub message: String,
    pub title: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    StartGroup(String),
    EndGroup,
    Debug(String),
    Annotate(Annotation),
    /// From now on, this is a secret.
    Mask(String),
    /// Commands start or stop to count.
    Switched,
    /// One that doesn't work, and what to do instead.
    Refused(&'static str),
}

/// Reads the lines of one step.
#[derive(Debug, Default)]
pub struct Reader {
    /// What makes commands count again after `::stop-commands::`.
    resumed_by: Option<String>,
}

impl Reader {
    /// The command that a line is, if it's one.
    pub fn read(&mut self, line: &str) -> Option<Command> {
        let line = line.trim_start();
        // The older way to write them, which some actions still use for these.
        let old = ["##[add-matcher", "##[remove-matcher"];
        if self.resumed_by.is_none() && old.iter().any(|old| line.starts_with(old)) {
            return Some(Command::Switched);
        }
        let rest = line.strip_prefix("::")?;
        let (head, message) = rest.split_once("::")?;
        if let Some(token) = &self.resumed_by {
            if head.trim() != token {
                return None;
            }
            self.resumed_by = None;
            return Some(Command::Switched);
        }
        let head = head.trim_start();
        let (name, properties) = head.split_once(' ').unwrap_or((head, ""));
        let message = unescape(message, &TEXT);
        Some(match name.to_ascii_lowercase().as_str() {
            "group" => Command::StartGroup(message),
            "endgroup" => Command::EndGroup,
            "debug" => Command::Debug(message),
            "error" => annotation(Level::Error, message, properties),
            "warning" => annotation(Level::Warning, message, properties),
            "notice" => annotation(Level::Notice, message, properties),
            "add-mask" => Command::Mask(message),
            // Without a word to wait for, or with one that is a command, it
            // would never end or end by accident.
            "stop-commands" if message.trim().is_empty() || is_known(message.trim()) => {
                Command::Refused("Give `::stop-commands::` a random word that ends it.")
            }
            "stop-commands" => {
                self.resumed_by = Some(message.trim().to_owned());
                Command::Switched
            }
            "echo" | "add-matcher" | "remove-matcher" => Command::Switched,
            "set-output" => {
                Command::Refused("`::set-output` has no effect. Write to `$GITHUB_OUTPUT` instead.")
            }
            "save-state" => {
                Command::Refused("`::save-state` has no effect. Write to `$GITHUB_STATE` instead.")
            }
            "set-env" => {
                Command::Refused("`::set-env` has no effect. Write to `$GITHUB_ENV` instead.")
            }
            "add-path" => {
                Command::Refused("`::add-path` has no effect. Write to `$GITHUB_PATH` instead.")
            }
            _ => return None,
        })
    }
}

fn is_known(word: &str) -> bool {
    Reader::default().read(&format!("::{word}::x")).is_some()
}

fn annotation(level: Level, message: String, properties: &str) -> Command {
    let property = |wanted: &str| {
        let all = properties.split(',').filter_map(|p| p.split_once('='));
        let mut found = all.filter(|(name, _)| name.trim().eq_ignore_ascii_case(wanted));
        let value = unescape(found.next()?.1.trim(), &PROPERTY);
        (!value.is_empty()).then_some(value)
    };
    let number = |name: &str| property(name)?.parse().ok().filter(|line| *line > 0);
    let line = number("line");
    Command::Annotate(Annotation {
        level,
        message,
        title: property("title"),
        file: property("file"),
        line,
        end_line: number("endLine").filter(|end| line.is_some_and(|line| *end >= line)),
    })
}

type Escapes = [(&'static str, char)];

const TEXT: [(&str, char); 3] = [("%0D", '\r'), ("%0A", '\n'), ("%25", '%')];
const PROPERTY: [(&str, char); 5] = [
    ("%0D", '\r'),
    ("%0A", '\n'),
    ("%3A", ':'),
    ("%2C", ','),
    ("%25", '%'),
];

/// In one go, so that `%250A` is the text `%0A`.
fn unescape(text: &str, escapes: &Escapes) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        plain.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = rest.get(..3);
        let meant = escapes
            .iter()
            .find(|(escape, _)| code.is_some_and(|code| code.eq_ignore_ascii_case(escape)));
        let (c, length) = meant.map_or(('%', 1), |(_, c)| (*c, 3));
        plain.push(c);
        rest = &rest[length..];
    }
    plain + rest
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn read(line: &str) -> Option<Command> {
        Reader::default().read(line)
    }

    fn found(level: Level, message: &str) -> Annotation {
        Annotation {
            level,
            message: message.to_owned(),
            title: None,
            file: None,
            line: None,
            end_line: None,
        }
    }

    #[test]
    fn conf_ci_10_commands_are_read_as_on_github() {
        let text = |text: &str| text.to_owned();
        assert_eq!(
            read("::group::Build a"),
            Some(Command::StartGroup(text("Build a")))
        );
        assert_eq!(read("  ::endgroup::"), Some(Command::EndGroup));
        assert_eq!(
            read("::debug::a%0Ab%25%250A"),
            Some(Command::Debug(text("a\nb%%0A")))
        );
        assert_eq!(read("::add-mask::x::y"), Some(Command::Mask(text("x::y"))));
        let line = "::ERROR file=src/a%2Cb.rs,line=3,endLine=5,title=Oh%3A no::It's, broken";
        let expected = Annotation {
            title: Some(text("Oh: no")),
            file: Some(text("src/a,b.rs")),
            line: Some(3),
            end_line: Some(5),
            ..found(Level::Error, "It's, broken")
        };
        assert_eq!(read(line), Some(Command::Annotate(expected)));
        for line in [
            "::warning::x",
            "::warning line=0,file=::x",
            "::warning line=a,endLine=2::x",
        ] {
            let expected = Command::Annotate(found(Level::Warning, "x"));
            assert_eq!(read(line), Some(expected), "{line}");
        }
        for line in [
            "",
            "::",
            "::error",
            "a ::error::b",
            "std::vec::Vec",
            "::std::vec::Vec",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
    }

    #[test]
    fn conf_ci_07_printed_text_sets_no_outputs_or_variables() {
        for name in ["set-output", "save-state", "set-env", "Add-Path"] {
            let line = format!("::{name} name=a::b");
            assert!(matches!(read(&line), Some(Command::Refused(_))), "{line}");
        }
    }

    #[test]
    fn conf_ci_10_commands_can_be_stopped() {
        let mut reader = Reader::default();
        assert_eq!(
            reader.read("::stop-commands::Word1"),
            Some(Command::Switched)
        );
        for line in [
            "::error::x",
            "::word1::",
            "::stop-commands::other",
            "::Word1",
        ] {
            assert_eq!(reader.read(line), None, "{line}");
        }
        assert_eq!(reader.read("::Word1::"), Some(Command::Switched));
        assert!(reader.read("::error::x").is_some());
        for word in ["", " ", "error", "endgroup"] {
            let line = format!("::stop-commands::{word}");
            assert!(
                matches!(reader.read(&line), Some(Command::Refused(_))),
                "{line}"
            );
        }
        assert!(reader.read("::error::x").is_some());
    }

    proptest! {
        #[test]
        fn any_line_can_be_read(line in "(::)?[a-z%0-9A ü=,:-]{0,40}(::)?.{0,20}") {
            let _ = read(&line);
        }
    }
}
