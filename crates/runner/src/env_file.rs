// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The files in which a step leaves outputs, variables, and paths, such as
//! `$GITHUB_OUTPUT`.

/// The names and values of a file, in its order. A line is `name=value`, or
/// `name<<WORD` with the value in the lines up to one that is only `WORD`.
/// An error names the line.
pub fn values(text: &str) -> Result<Vec<(String, String)>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut values = Vec::new();
    let mut lines = text.split('\n').zip(1..);
    while let Some((line, number)) = lines.next() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        // Whichever comes first, since both can be in a value.
        let (name, value) = match (line.find('='), line.find("<<")) {
            (equals, Some(at)) if equals.is_none_or(|equals| at < equals) => {
                let word = &line[at + 2..];
                if word.trim().is_empty() {
                    return Err(format!(
                        "line {number}: `<<` needs a word that ends the value"
                    ));
                }
                let value = until(&mut lines, word)
                    .ok_or_else(|| format!("line {number}: no line `{word}` ends the value"))?;
                (&line[..at], value)
            }
            (Some(at), _) => (&line[..at], line[at + 1..].to_owned()),
            _ => return Err(format!("line {number}: expected `name=value`")),
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("line {number}: the name is missing"));
        }
        values.push((name.to_owned(), value));
    }
    Ok(values)
}

/// The lines before the one that is only `word`.
fn until<'a>(lines: &mut impl Iterator<Item = (&'a str, usize)>, word: &str) -> Option<String> {
    let mut value: Option<String> = None;
    for (line, _) in lines {
        if line.strip_suffix('\r').unwrap_or(line) == word {
            let value = value.unwrap_or_default();
            return Some(value.strip_suffix('\r').unwrap_or(&value).to_owned());
        }
        match &mut value {
            None => value = Some(line.to_owned()),
            Some(value) => {
                value.push('\n');
                value.push_str(line);
            }
        }
    }
    None
}

/// Why a step can't set a variable for the steps after it, if it can't. The
/// runner's own ones say where things are, and `NODE_OPTIONS` would run code
/// in every action.
pub fn why_not_variable(name: &str) -> Option<String> {
    let upper = name.to_uppercase();
    let is_own = upper.starts_with("GITHUB_")
        || upper.starts_with("RUNNER_")
        || upper.starts_with("SLATH_")
        || upper == "NODE_OPTIONS";
    if is_own {
        return Some(format!("a step can’t set `{name}`"));
    }
    (name.contains(['\0', '=']) || name.chars().any(char::is_whitespace))
        .then(|| "a variable’s name can’t have spaces or `=`".to_owned())
}

/// The directories of a `$GITHUB_PATH` file. The last one comes first in
/// `PATH`.
#[must_use]
pub fn paths(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines.rev().map(str::to_owned).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(String, String)> {
        values(text).unwrap()
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        of.iter().map(own).collect()
    }

    #[test]
    fn conf_ci_10_environment_files_are_read_as_on_github() {
        for (text, expected) in [
            ("", &[][..]),
            ("\n \n", &[]),
            ("a=1\nb = 2 \n", &[("a", "1"), ("b", " 2 ")]),
            ("a=\nb=x=y<<z", &[("a", ""), ("b", "x=y<<z")]),
            ("\u{feff}a=1\r\nb=2\r\n", &[("a", "1"), ("b", "2")]),
            (
                "a<<E\none\n\n two=2\nE\nb=3",
                &[("a", "one\n\n two=2"), ("b", "3")],
            ),
            ("a<<E=F\nx\nE\nE=F\n", &[("a", "x\nE")]),
            ("a<<E\r\none\r\ntwo\r\nE\r\n", &[("a", "one\r\ntwo")]),
            ("a<<E\nE\n", &[("a", "")]),
            ("a<<E\n\nE\n", &[("a", "")]),
            ("a<<E\n\n\nE\n", &[("a", "\n")]),
            ("a=1\na=2", &[("a", "1"), ("a", "2")]),
        ] {
            assert_eq!(read(text), pairs(expected), "{text:?}");
        }
    }

    #[test]
    fn conf_ci_05_mistakes_in_environment_files_name_the_line() {
        for (text, line, why) in [
            ("a=1\nb", 2, "expected `name=value`"),
            ("=1", 1, "the name is missing"),
            ("\na<<\nx", 2, "needs a word"),
            ("a<<E\nx\n E", 1, "no line `E`"),
        ] {
            let error = values(text).unwrap_err();
            assert!(error.starts_with(&format!("line {line}: ")), "{error}");
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn conf_ci_04_steps_cannot_change_the_runners_own_variables() {
        for name in [
            "GITHUB_SHA",
            "runner_temp",
            "SLATH_X",
            "Node_Options",
            "a b",
            "",
        ] {
            assert_eq!(why_not_variable(name).is_some(), !name.is_empty(), "{name}");
        }
        for name in ["PATH", "MY_GITHUB_X", "a.b-c"] {
            assert_eq!(why_not_variable(name), None, "{name}");
        }
    }

    #[test]
    fn conf_ci_10_the_last_path_comes_first() {
        assert_eq!(paths("/a b\r\n\n/c\n"), ["/c", "/a b"]);
    }
}
