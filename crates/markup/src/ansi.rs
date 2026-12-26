// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What programs print for a terminal, as HTML.
//!
//! Colors become one of a few classes, so that they stay readable in every
//! theme whatever a program asks for. Everything else that would control a
//! terminal is left out.

use std::fmt::Write as _;

use crate::reveal_hidden;

const ESCAPE: char = '\u{1b}';

/// How the text after a code looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    color: Option<&'static str>,
    is_bold: bool,
    is_dim: bool,
    is_italic: bool,
    is_underlined: bool,
    is_inverted: bool,
    has_background: bool,
}

/// One line of a program's output as escaped HTML. Each line starts without
/// a style, so it looks the same whether or not those before it are shown.
#[must_use]
pub fn line_html(line: &str) -> String {
    let mut html = String::with_capacity(line.len() + 16);
    let mut style = Style::default();
    let mut rest = line;
    while let Some(at) = rest.find(ESCAPE) {
        style.write(&rest[..at], &mut html);
        let (codes, after) = sequence(&rest[at + ESCAPE.len_utf8()..]);
        if let Some(codes) = codes {
            style.change(codes);
        }
        rest = after;
    }
    style.write(rest, &mut html);
    html
}

/// One line of a program's output as plain text.
#[must_use]
pub fn line_text(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(ESCAPE) {
        text.extend(rest[..at].chars().filter(is_shown));
        rest = sequence(&rest[at + ESCAPE.len_utf8()..]).1;
    }
    text.extend(rest.chars().filter(is_shown));
    text
}

fn is_shown(c: &char) -> bool {
    !c.is_control() || *c == '\t'
}

/// The codes of a sequence that changes the style, if it's one, and what
/// follows it. `text` starts after the escape character.
fn sequence(text: &str) -> (Option<&str>, &str) {
    let mut chars = text.chars();
    match chars.next() {
        Some('[') => {
            let body = &text[1..];
            let Some(end) = body.find(|c: char| !matches!(c, ' '..='?')) else {
                return (None, "");
            };
            let after = &body[end..];
            match after.chars().next() {
                Some('m') => (Some(&body[..end]), &after[1..]),
                Some('@'..='~') => (None, &after[1..]),
                // It's broken off.
                _ => (None, after),
            }
        }
        // A title or the address of a link. The link's text comes after it.
        Some(']' | 'P' | 'X' | '^' | '_') => {
            let end = text.find(['\u{7}', ESCAPE]).unwrap_or(text.len());
            let after = &text[end..];
            let after = after.strip_prefix('\u{7}').unwrap_or(after);
            (None, after.strip_prefix("\u{1b}\\").unwrap_or(after))
        }
        // Choosing a character set takes one more.
        Some('(' | ')' | '*' | '+' | '#' | '%') => {
            chars.next();
            (None, chars.as_str())
        }
        Some(' '..='~') => (None, chars.as_str()),
        _ => (None, text),
    }
}

impl Style {
    fn write(self, text: &str, html: &mut String) {
        let text: String = text.chars().filter(is_shown).collect();
        if text.is_empty() {
            return;
        }
        let text = reveal_hidden(&text);
        let classes = self.classes();
        if !classes.is_empty() {
            let _ = write!(html, "<span class=\"{}\">", classes.join(" "));
        }
        for c in text.chars() {
            match c {
                '&' => html.push_str("&amp;"),
                '<' => html.push_str("&lt;"),
                '>' => html.push_str("&gt;"),
                '"' => html.push_str("&quot;"),
                '\'' => html.push_str("&#39;"),
                c => html.push(c),
            }
        }
        if !classes.is_empty() {
            html.push_str("</span>");
        }
    }

    fn classes(self) -> Vec<&'static str> {
        let with = |holds: bool, class| holds.then_some(class);
        // Dim text would be hard to read in a color of its own.
        let color = self.color.or(with(self.is_dim, "ansi-gray"));
        let all = [
            color,
            with(self.is_bold, "ansi-bold"),
            with(self.is_italic, "ansi-italic"),
            with(self.is_underlined, "ansi-underline"),
            with(self.is_inverted || self.has_background, "ansi-marked"),
        ];
        all.into_iter().flatten().collect()
    }

    fn change(&mut self, codes: &str) {
        let mut codes = codes.split([';', ':']).map(|code| match code {
            "" => Some(0),
            code => code.parse::<u8>().ok(),
        });
        while let Some(code) = codes.next() {
            match code {
                Some(0) => *self = Self::default(),
                Some(1) => self.is_bold = true,
                Some(2) => self.is_dim = true,
                Some(3) => self.is_italic = true,
                Some(4) => self.is_underlined = true,
                Some(7) => self.is_inverted = true,
                Some(22) => (self.is_bold, self.is_dim) = (false, false),
                Some(23) => self.is_italic = false,
                Some(24) => self.is_underlined = false,
                Some(27) => self.is_inverted = false,
                Some(code @ 30..=37) => self.color = basic(code - 30),
                Some(code @ 90..=97) => self.color = basic(code - 90 + 8),
                Some(39) => self.color = None,
                Some(40..=47 | 100..=107) => self.has_background = true,
                Some(49) => self.has_background = false,
                Some(38) => self.color = extended(&mut codes),
                Some(48) => {
                    extended(&mut codes);
                    self.has_background = true;
                }
                _ => {}
            }
        }
    }
}

/// One of a terminal's 16 colors. Black and white are the normal text,
/// since one of them couldn't be seen.
fn basic(number: u8) -> Option<&'static str> {
    match number {
        1 | 9 => Some("ansi-red"),
        2 | 10 => Some("ansi-green"),
        3 | 11 => Some("ansi-yellow"),
        4 | 12 => Some("ansi-blue"),
        5 | 13 => Some("ansi-magenta"),
        6 | 14 => Some("ansi-cyan"),
        8 => Some("ansi-gray"),
        _ => None,
    }
}

/// A color of the larger palettes: `5;<number>` or `2;<red>;<green>;<blue>`.
fn extended(codes: &mut impl Iterator<Item = Option<u8>>) -> Option<&'static str> {
    let mut next = || codes.next().flatten();
    match next()? {
        5 => match next()? {
            number @ 0..=15 => basic(number),
            number @ 16..=231 => {
                let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
                let cube = number - 16;
                nearest(level(cube / 36), level(cube / 6 % 6), level(cube % 6))
            }
            number => {
                let gray = 8 + (number - 232) * 10;
                nearest(gray, gray, gray)
            }
        },
        2 => nearest(next()?, next()?, next()?),
        _ => None,
    }
}

/// The class whose hue is the nearest.
fn nearest(red: u8, green: u8, blue: u8) -> Option<&'static str> {
    let [r, g, b] = [red, green, blue].map(i32::from);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let range = most - least;
    if range < 32 {
        return (64..=160).contains(&most).then_some("ansi-gray");
    }
    let hue = if most == r {
        60 * (g - b) / range
    } else if most == g {
        120 + 60 * (b - r) / range
    } else {
        240 + 60 * (r - g) / range
    };
    Some(match hue.rem_euclid(360) {
        25..70 => "ansi-yellow",
        70..160 => "ansi-green",
        160..200 => "ansi-cyan",
        200..260 => "ansi-blue",
        260..335 => "ansi-magenta",
        _ => "ansi-red",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_become_classes() {
        for (line, html) in [
            ("plain", "plain"),
            (
                "\u{1b}[31mred\u{1b}[0m not",
                r#"<span class="ansi-red">red</span> not"#,
            ),
            (
                "\u{1b}[1;32mok\u{1b}[m.",
                r#"<span class="ansi-green ansi-bold">ok</span>."#,
            ),
            (
                "\u{1b}[1ma\u{1b}[22mb",
                r#"<span class="ansi-bold">a</span>b"#,
            ),
            ("\u{1b}[2mdim", r#"<span class="ansi-gray">dim</span>"#),
            (
                "\u{1b}[94mb\u{1b}[39mn",
                r#"<span class="ansi-blue">b</span>n"#,
            ),
            (
                "\u{1b}[41;37merror",
                r#"<span class="ansi-marked">error</span>"#,
            ),
            ("\u{1b}[38;5;208mx", r#"<span class="ansi-yellow">x</span>"#),
            ("\u{1b}[38;5;245mx", r#"<span class="ansi-gray">x</span>"#),
            (
                "\u{1b}[38;2;250;20;20;3mx",
                r#"<span class="ansi-red ansi-italic">x</span>"#,
            ),
            (
                "\u{1b}[48;5;1;4mx",
                r#"<span class="ansi-underline ansi-marked">x</span>"#,
            ),
            // Black and white can't both be seen.
            ("\u{1b}[30ma\u{1b}[97mb\u{1b}[38;5;231mc", "abc"),
        ] {
            assert_eq!(line_html(line), html, "{line:?}");
        }
    }

    #[test]
    fn plain_text_has_only_the_text() {
        for (line, text) in [
            ("a\tb <c>", "a\tb <c>"),
            (
                "\u{1b}[1;31mred\u{1b}[0m \u{1b}]0;title\u{7}x\u{8}",
                "red x",
            ),
            ("ends with\u{1b}[", "ends with"),
        ] {
            assert_eq!(line_text(line), text);
        }
    }

    #[test]
    fn nothing_else_controls_anything() {
        for (line, html) in [
            ("<b a=\"'&\">", "&lt;b a=&quot;&#39;&amp;&quot;&gt;"),
            (
                "\u{1b}[31m<i>",
                r#"<span class="ansi-red">&lt;i&gt;</span>"#,
            ),
            ("a\u{1b}[2Kb\u{1b}[10;3Hc\u{1b}[?25ld", "abcd"),
            ("\u{1b}]0;title\u{7}a", "a"),
            (
                "\u{1b}]8;;https://example.com\u{1b}\\text\u{1b}]8;;\u{1b}\\",
                "text",
            ),
            ("\u{1b}(Ba\u{1b}7b\u{1b}=c", "abc"),
            ("a\u{8}\u{0}\u{7}\tb\u{9b}", "a\tb"),
            // Broken off, or not a code.
            ("a\u{1b}", "a"),
            ("a\u{1b}[", "a"),
            ("a\u{1b}[31", "a"),
            ("a\u{1b}[3ä", "aä"),
            ("a\u{1b}ä", "aä"),
            ("a\u{1b}]0;never ends", "a"),
            ("\u{1b}[999;38;5mb", "b"),
            ("\u{1b}[\u{1b}[31mb", r#"<span class="ansi-red">b</span>"#),
            // Text that would change how the rest is read.
            ("a\u{202e}b", "a[U+202E]b"),
        ] {
            assert_eq!(line_html(line), html, "{line:?}");
        }
    }
}
