// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Finds out how the expressions in a shell script are quoted, so that a
//! variable can take their place.
//!
//! This reads just enough of the shell's syntax for that. Where it can't be
//! sure, it says so, and the script stays as it is.

use std::ops::Range;

use crate::template::expression_end;

/// An expression in a script.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    /// Where it stands, with its braces.
    pub range: Range<usize>,
    /// None where a variable would do something else than its value.
    pub place: Option<Place>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// The shell replaces variables here.
    Open,
    /// In single quotes, which have to end before a variable.
    Quoted,
}

/// What the shell is in the middle of.
enum Frame {
    /// Commands: the script itself, or those inside `$(…)`, `(…)`, or
    /// backticks.
    Code(Code),
    /// Double quotes.
    Double,
    /// `${…}`
    Parameter,
    /// `((…))`, with the parentheses open in it.
    Arithmetic(usize),
}

#[derive(Default)]
struct Code {
    /// What ends it; none for the script itself.
    end: Option<char>,
    /// Whether its output becomes a part of a word around it.
    substitution: bool,
    /// The word so far; an expression in it is a NUL.
    word: String,
    /// The word is an argument, not the command.
    argument: bool,
    /// The command reads its arguments as code, as `eval` does.
    evaluates: bool,
    /// The command is a shell, which reads its input as code.
    shell: bool,
}

struct Heredoc {
    delimiter: String,
    tabs: bool,
    /// Nothing in it is replaced.
    literal: bool,
    evaluates: bool,
}

struct Scanner<'s> {
    script: &'s str,
    at: usize,
    frames: Vec<Frame>,
    /// Here-documents that start in the next line.
    heredocs: Vec<Heredoc>,
    /// Up to here, values are computed with, which can run code in them.
    numbers_until: usize,
    found: Vec<Found>,
}

/// The expressions of a script in their order; none if the script can't be
/// read with certainty.
pub(super) fn expressions(script: &str) -> Option<Vec<Found>> {
    let mut scanner = Scanner {
        script,
        at: 0,
        frames: vec![Frame::Code(Code::default())],
        heredocs: Vec::new(),
        numbers_until: 0,
        found: Vec::new(),
    };
    while !scanner.rest().is_empty() {
        scanner.step()?;
    }
    let ended = scanner.frames.len() == 1 && scanner.heredocs.is_empty();
    ended.then_some(scanner.found)
}

/// Words after which another command follows.
const KEYWORDS: [&str; 10] = [
    "if", "then", "elif", "else", "while", "until", "do", "!", "{", "time",
];
const SHELLS: [&str; 6] = ["sh", "bash", "dash", "zsh", "ksh", "ssh"];
const EVALUATES: [&str; 3] = ["eval", "trap", "ssh"];
/// These make `[[ … ]]` compute both sides.
const COMPARE_NUMBERS: [&str; 6] = [" -eq ", " -ne ", " -lt ", " -le ", " -gt ", " -ge "];

impl<'s> Scanner<'s> {
    fn rest(&self) -> &'s str {
        &self.script[self.at..]
    }

    fn step(&mut self) -> Option<()> {
        let c = self.rest().chars().next()?;
        if self.rest().starts_with("${{") {
            let place = self.place();
            self.expression(place)?;
            if let Some(Frame::Code(code)) = self.frames.last_mut() {
                code.word.push('\0');
            }
            return Some(());
        }
        match self.frames.last_mut()? {
            Frame::Code(_) => self.code(c),
            Frame::Double => match c {
                '"' => {
                    self.frames.pop();
                    self.skip(1)
                }
                '`' if self.in_backticks() => None,
                '`' => self.open('`', 1),
                '\n' if !self.heredocs.is_empty() => None,
                '\\' => self.escape(),
                '$' => self.dollar(),
                _ => self.skip(c.len_utf8()),
            },
            Frame::Parameter => match c {
                '}' => {
                    self.frames.pop();
                    self.skip(1)
                }
                '\'' | '"' | '`' => None,
                '\\' => self.escape(),
                '$' => self.dollar(),
                _ => self.skip(c.len_utf8()),
            },
            Frame::Arithmetic(open) => match c {
                '(' => {
                    *open += 1;
                    self.skip(1)
                }
                ')' if *open > 0 => {
                    *open -= 1;
                    self.skip(1)
                }
                ')' if self.rest().starts_with("))") => {
                    self.frames.pop();
                    self.skip(2)
                }
                ')' | '\'' | '"' | '`' => None,
                '\\' => self.escape(),
                '$' => self.dollar(),
                _ => self.skip(c.len_utf8()),
            },
        }
    }

    // It always succeeds, to stand at the end of a match.
    #[allow(clippy::unnecessary_wraps)]
    fn skip(&mut self, bytes: usize) -> Option<()> {
        self.at += bytes;
        Some(())
    }

    /// Notes the expression that starts here and goes on behind it.
    fn expression(&mut self, place: Option<Place>) -> Option<()> {
        let end = self.at + 3 + expression_end(&self.rest()[3..])? + 2;
        let range = self.at..end;
        self.found.push(Found { range, place });
        self.at = end;
        Some(())
    }

    fn place(&self) -> Option<Place> {
        let (before, after) = (&self.script[..self.at], self.rest());
        if !self.stands_alone(before) || self.at < self.numbers_until || self.evaluates() {
            return None;
        }
        match self.frames.last()? {
            Frame::Parameter | Frame::Arithmetic(_) => None,
            Frame::Double => Some(Place::Open),
            Frame::Code(code) => {
                // The value may be a keyword, the name in an assignment, or
                // a command with its arguments.
                let is_code =
                    !code.argument && code.word.chars().all(|c| c == '\0' || is_name_part(c));
                let length = 3 + expression_end(&after[3..])? + 2;
                // `{1..3}` and `~name` are replaced before variables are,
                // and what's in `[…]` may be computed.
                let special = before.ends_with("..")
                    || before.ends_with('~')
                    || after[length..].starts_with("..")
                    || code.word.contains('[');
                (!is_code && !special).then_some(Place::Open)
            }
        }
    }

    /// Whether what's before would act on a variable as on its value.
    /// `\` and `$` wouldn't, and `$name` would go on with the value.
    fn stands_alone(&self, before: &str) -> bool {
        // An expression that stays keeps those that continue it.
        let continues = |found: &Found| found.place.is_none() && found.range.end == before.len();
        !before.ends_with('\\')
            && !before.trim_end_matches(is_name_part).ends_with('$')
            && !self.found.last().is_some_and(continues)
    }

    fn evaluates(&self) -> bool {
        let mut frames = self.frames.iter();
        frames.any(|frame| matches!(frame, Frame::Code(code) if code.evaluates))
    }

    fn in_backticks(&self) -> bool {
        let mut frames = self.frames.iter();
        frames.any(|frame| matches!(frame, Frame::Code(code) if code.end == Some('`')))
    }

    fn escape(&mut self) -> Option<()> {
        // Backticks take a backslash away first.
        if self.in_backticks() {
            return None;
        }
        self.at += 1;
        // `\${{` is left to `place`.
        if !self.rest().starts_with("${{") {
            self.at += self.rest().chars().next().map_or(0, char::len_utf8);
        }
        Some(())
    }

    fn open(&mut self, end: char, length: usize) -> Option<()> {
        self.frames.push(Frame::Code(Code {
            end: Some(end),
            substitution: true,
            ..Code::default()
        }));
        self.skip(length)
    }

    fn dollar(&mut self) -> Option<()> {
        let rest = self.rest();
        let in_code = if let Some(Frame::Code(code)) = self.frames.last_mut() {
            code.word.push('$');
            true
        } else {
            false
        };
        if rest.starts_with("$((") {
            self.frames.push(Frame::Arithmetic(0));
            self.skip(3)
        } else if rest.starts_with("$(") {
            self.open(')', 2)
        } else if rest.starts_with("$[") {
            None
        } else if rest.starts_with("${") {
            self.frames.push(Frame::Parameter);
            self.skip(2)
        } else if in_code && rest.starts_with("$'") {
            self.ansi()
        } else {
            self.skip(1)
        }
    }

    fn code(&mut self, c: char) -> Option<()> {
        let rest = self.rest();
        let in_backticks = self.in_backticks();
        let Some(Frame::Code(code)) = self.frames.last_mut() else {
            return None;
        };
        match c {
            '\\' => {
                code.word.push(c);
                self.escape()
            }
            '\'' => {
                code.word.push(c);
                self.single()
            }
            '"' => {
                code.word.push(c);
                self.frames.push(Frame::Double);
                self.skip(1)
            }
            '`' if code.end == Some('`') => {
                self.end_word()?;
                self.frames.pop();
                self.skip(1)
            }
            '`' if in_backticks => None,
            '`' => {
                code.word.push(c);
                self.open('`', 1)
            }
            '$' => self.dollar(),
            '#' if code.word.is_empty() => self.comment(),
            '<' if rest.starts_with("<<<") => {
                self.end_word()?;
                // A shell reads the text that follows as code.
                if let Some(Frame::Code(code)) = self.frames.last_mut() {
                    code.evaluates |= code.shell;
                }
                self.skip(3)
            }
            '<' if rest.starts_with("<<") => self.heredoc(),
            '(' if rest.starts_with("((") && code.word.is_empty() && !code.argument => {
                self.frames.push(Frame::Arithmetic(0));
                self.skip(2)
            }
            '(' => {
                let list = code.word.ends_with('=');
                self.end_word()?;
                self.frames.push(Frame::Code(Code {
                    end: Some(')'),
                    argument: list,
                    ..Code::default()
                }));
                self.skip(1)
            }
            ')' => {
                self.end_word()?;
                self.close()
            }
            '\n' => {
                self.end_command()?;
                self.at += 1;
                self.heredoc_bodies()
            }
            ';' | '|' => {
                self.end_command()?;
                self.skip(1)
            }
            '&' => {
                // `2>&1` and `&>file` go on with the command.
                if self.script[..self.at].ends_with(['<', '>']) || rest.starts_with("&>") {
                    self.end_word()?;
                } else {
                    self.end_command()?;
                }
                self.skip(1)
            }
            ' ' | '\t' | '<' | '>' => {
                self.end_word()?;
                self.skip(1)
            }
            _ => {
                code.word.push(c);
                self.skip(c.len_utf8())
            }
        }
    }

    /// Ends what a parenthesis opened. One that nothing opened belongs to
    /// `case`; like the end of a group, a command follows it.
    fn close(&mut self) -> Option<()> {
        let substitution = match self.frames.last()? {
            Frame::Code(code) if code.end == Some(')') => {
                let substitution = code.substitution;
                self.frames.pop();
                substitution
            }
            _ => false,
        };
        if !substitution {
            self.end_command()?;
        }
        self.skip(1)
    }

    fn end_command(&mut self) -> Option<()> {
        self.end_word()?;
        if let Some(Frame::Code(code)) = self.frames.last_mut() {
            code.argument = false;
            code.evaluates = false;
            code.shell = false;
        }
        Some(())
    }

    fn end_word(&mut self) -> Option<()> {
        let rest = self.rest();
        let quoted = self.frames.iter().any(|f| matches!(f, Frame::Double));
        let Some(Frame::Code(code)) = self.frames.last_mut() else {
            return Some(());
        };
        let word = std::mem::take(&mut code.word);
        if word.is_empty() {
            return Some(());
        }
        let command = word.rsplit('/').next().unwrap_or_default();
        code.shell |= SHELLS.contains(&command);
        // `-c` also with others, as in `bash -ec`.
        let option = word
            .strip_prefix('-')
            .and_then(|word| word.strip_suffix('c'));
        let passes_code = option.is_some_and(|o| o.chars().all(|c| c.is_ascii_lowercase()));
        code.evaluates |= EVALUATES.contains(&command) || passes_code;
        if code.argument || KEYWORDS.contains(&word.as_str()) || is_assignment(&word) {
            return Some(());
        }
        code.argument = true;
        match word.as_str() {
            // Its `)` would look like the end of the `$(` it's in.
            "case" if quoted => return None,
            "let" => self.numbers_until = self.at + rest.find('\n').unwrap_or(rest.len()),
            "[[" => {
                let length = rest.find("]]").unwrap_or(rest.len());
                if COMPARE_NUMBERS.iter().any(|op| rest[..length].contains(op)) {
                    self.numbers_until = self.at + length;
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Single quotes: nothing in them means anything to the shell.
    fn single(&mut self) -> Option<()> {
        self.at += 1;
        let place = (!self.evaluates()).then_some(Place::Quoted);
        loop {
            match self.rest().chars().next()? {
                '\'' => return self.skip(1),
                '$' if self.rest().starts_with("${{") => self.expression(place)?,
                '\n' if !self.heredocs.is_empty() => return None,
                c => self.at += c.len_utf8(),
            }
        }
    }

    /// `$'…'`, which has escapes of its own.
    fn ansi(&mut self) -> Option<()> {
        self.at += 2;
        loop {
            match self.rest().chars().next()? {
                '\'' => return self.skip(1),
                '\\' => self.escape()?,
                '$' if self.rest().starts_with("${{") => self.expression(None)?,
                '\n' if !self.heredocs.is_empty() => return None,
                c => self.at += c.len_utf8(),
            }
        }
    }

    fn comment(&mut self) -> Option<()> {
        if self.in_backticks() {
            return None;
        }
        while !self.rest().is_empty() && !self.rest().starts_with('\n') {
            if self.rest().starts_with("${{") {
                self.expression(Some(Place::Open))?;
            } else {
                self.at += self.rest().chars().next()?.len_utf8();
            }
        }
        Some(())
    }

    fn heredoc(&mut self) -> Option<()> {
        self.end_word()?;
        let Some(Frame::Code(code)) = self.frames.last() else {
            return None;
        };
        let evaluates = code.shell || self.evaluates();
        let rest = &self.rest()[2..];
        let tabs = rest.starts_with('-');
        let rest = rest[usize::from(tabs)..].trim_start_matches([' ', '\t']);
        let ends = |c: char| c.is_whitespace() || ";|&<>()".contains(c);
        let written = &rest[..rest.find(ends).unwrap_or(rest.len())];
        if written.is_empty() || written.contains(['$', '`']) {
            return None;
        }
        let delimiter = written.replace(['\'', '"', '\\'], "");
        self.heredocs.push(Heredoc {
            literal: delimiter != written,
            delimiter,
            tabs,
            evaluates,
        });
        self.at = self.script.len() - rest.len() + written.len();
        Some(())
    }

    /// Reads the here-documents that start in this line.
    fn heredoc_bodies(&mut self) -> Option<()> {
        for heredoc in std::mem::take(&mut self.heredocs) {
            loop {
                let line = self.rest().split_inclusive('\n').next()?;
                let end = self.at + line.len();
                let text = line.trim_end_matches('\n');
                let text = if heredoc.tabs {
                    text.trim_start_matches('\t')
                } else {
                    text
                };
                if text == heredoc.delimiter {
                    self.at = end;
                    break;
                }
                self.heredoc_line(end, &heredoc)?;
            }
        }
        Some(())
    }

    fn heredoc_line(&mut self, end: usize, heredoc: &Heredoc) -> Option<()> {
        let start = self.at;
        while let Some(offset) = self.script[self.at..end].find("${{") {
            self.at += offset;
            let alone = self.stands_alone(&self.script[..self.at]);
            let before = &self.script[start..self.at];
            let in_parameter = before.rfind("${") > before.rfind('}');
            let fits = alone && !(heredoc.literal || heredoc.evaluates || in_parameter);
            self.expression(fits.then_some(Place::Open))?;
            if self.at > end {
                return None;
            }
        }
        // Commands in it would need reading, too.
        let line = &self.script[start..end];
        self.at = end;
        (heredoc.literal || !(line.contains("$(") || line.contains('`'))).then_some(())
    }
}

pub(super) fn is_name_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let name = name.strip_suffix('+').unwrap_or(name);
        !name.is_empty() && name.chars().all(is_name_part)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// `$` for a variable, `'` for one in single quotes, and `-` for an
    /// expression that has to stay.
    fn places(script: &str) -> Option<String> {
        let found = expressions(&script.replace('@', "${{ '\"' }}"))?;
        let sign = |found: &Found| match found.place {
            Some(Place::Open) => '$',
            Some(Place::Quoted) => '\'',
            None => '-',
        };
        Some(found.iter().map(sign).collect())
    }

    #[test]
    fn quotes_decide_how_a_variable_is_written() {
        for (script, expected) in [
            ("echo @ \"a @\" 'b @'", "$$'"),
            ("echo \"it's @\" # don't @\necho '@'", "$$'"),
            ("echo \"$(cat '@' \"@\")@\"", "'$$"),
            ("echo \"`cat '@'`@\"", "'$"),
            ("echo a\\'@ ${x}@ ${x:-y}'@' $x-@", "$$'$"),
            ("A=@ B='@' make x=@ -j@", "$'$$"),
            ("./bin/@/tool \"@\"/x", "$$"),
            ("if [ @ = 1 ] && [[ \"@\" == a ]]; then echo @; fi", "$$$"),
            ("list=(a @ b)\nfor x in @; do echo @; done", "$$$"),
            ("make 2>&1 @ &>@", "$$"),
            ("case @ in\n  a) echo @ ;;\n  (b) echo '@' ;;\nesac", "$$'"),
            ("f() { echo @; }\n(cd @ && make)", "$$"),
            ("echo $((1 + (2))) @", "$"),
        ] {
            assert_eq!(places(script).as_deref(), Some(expected), "{script}");
        }
    }

    #[test]
    fn conf_ci_07_fix_a_value_that_is_code_stays() {
        for script in [
            "@",
            "@ --all",
            "if @; then x; fi",
            "make && @",
            "make | @",
            "f() { @; }",
            "a) @",
            "A=1 @",
            "NAME_@=1",
            "(@)",
            "$(@)",
            "eval \"echo @\"",
            "bash -ec 'echo @'",
            "ssh host \"echo $(echo @)\"",
            "trap 'rm @' EXIT",
            "bash <<< @",
            "sh -s <<E\necho @\nE",
        ] {
            assert_eq!(places(script).as_deref(), Some("-"), "{script}");
        }
        assert_eq!(places("eval x; echo @").as_deref(), Some("$"));
    }

    #[test]
    fn conf_ci_07_fix_a_value_that_is_computed_with_stays() {
        for script in [
            "echo $((@ + 1))",
            "((x = @))",
            "let x=@",
            "x[@]=1",
            "if [[ \"@\" -eq 1 ]]; then x; fi",
        ] {
            assert_eq!(places(script).as_deref(), Some("-"), "{script}");
        }
        assert_eq!(places("[ @ -eq 1 ]").as_deref(), Some("$"));
    }

    #[test]
    fn a_value_the_shell_reads_before_variables_stays() {
        for script in [
            "echo $@",
            "echo \\@",
            "echo {1..@}",
            "echo {@..3}",
            "ls ~@",
            "echo ${x:-@}",
            "echo $'@'",
            "echo $x@",
            "echo \"$x@\"",
            "cat <<E\n$x@\nE",
        ] {
            assert_eq!(places(script).as_deref(), Some("-"), "{script}");
        }
        assert_eq!(places("echo $x@@ @").as_deref(), Some("--$"));
    }

    #[test]
    fn here_documents_have_quotes_of_their_own() {
        for (script, expected) in [
            ("cat <<E\n'@' ${x} @\nE\necho '@'", "$$'"),
            ("cat <<'E' | tee @\n@\nE\necho @", "$-$"),
            ("cat <<-\"E F\"\n@\n\tE F\necho @", "-$"),
            ("cat <<A <<B\n@\nA\n${x:-@}\nB", "$-"),
            ("x=$(cat <<E\n@\nE\n)", "$"),
            ("cat <<< @ >x", "$"),
        ] {
            let read = places(script);
            // A delimiter with a space isn't read.
            let expected = (!script.contains("E F")).then_some(expected);
            assert_eq!(read.as_deref(), expected, "{script}");
        }
    }

    #[test]
    fn what_cannot_be_read_with_certainty_is_not_changed() {
        for script in [
            "echo '@",
            "echo \"@",
            "echo $(@",
            "cat <<E\n@",
            "cat <<E\n$(echo @)\nE",
            "cat <<@\n@",
            "echo `echo \\\"@\\\"`",
            "echo \"$(case x in a) echo @;; esac)\"",
            "echo ${x:-\"@\"}",
            "echo $[@]",
            "cat <<E 'a\nb'\n@\nE",
        ] {
            assert_eq!(places(script), None, "{script}");
        }
    }
}
