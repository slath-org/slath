// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hidden characters: characters that change how text reads without
//! showing, the usual way to smuggle instructions past a reviewer in a file
//! or an issue. One detector serves the diff fact, the marker on text the
//! API serves, and the UI, which shows each one as `[U+XXXX]`.
//!
//! Counted: bidirectional controls, zero-width and invisible characters,
//! and tag characters. Two kinds need context so that scripts and emoji
//! that rely on them aren't reported: the zero-width joiner and non-joiner
//! count only next to ASCII, whitespace, or the edge of the text, and tag
//! characters don't count inside a flag emoji's tag sequence. A byte order
//! mark counts anywhere but at the start of a line.

/// The black flag that starts a flag emoji's tag sequence.
const BLACK_FLAG: char = '\u{1f3f4}';
/// The tag character that ends one.
const CANCEL_TAG: char = '\u{e007f}';
/// The most tag characters a flag sequence has (`gbsct` and the end).
const FLAG_TAGS_MAX: usize = 7;

/// Bidirectional controls (the Trojan Source characters).
#[must_use]
pub const fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// Zero-width and invisible characters that are hidden wherever they are.
const fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{180e}')
}

const fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

const fn is_tag(c: char) -> bool {
    matches!(c, '\u{e0000}'..='\u{e007f}')
}

/// Whether a joiner's neighbor leaves it nothing to join.
fn plain_neighbor(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_ascii() || c.is_whitespace())
}

/// The byte offsets of the hidden characters in `s`, in order.
#[must_use]
pub fn positions(s: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        let prev = i.checked_sub(1).map(|p| chars[p].1);
        if c == BLACK_FLAG {
            // A flag's tag sequence: spec tags, then the cancel tag.
            let tags = chars[i + 1..]
                .iter()
                .take_while(|(_, t)| is_tag(*t))
                .count();
            let run = &chars[i + 1..i + 1 + tags];
            let is_flag = (2..=FLAG_TAGS_MAX).contains(&tags)
                && run.last().is_some_and(|(_, t)| *t == CANCEL_TAG)
                && run[..tags - 1]
                    .iter()
                    .all(|(_, t)| matches!(t, '\u{e0020}'..='\u{e007e}'));
            if is_flag {
                i += 1 + tags;
                continue;
            }
        }
        let hidden = if is_bidi(c) || is_invisible(c) || is_tag(c) {
            true
        } else if c == '\u{feff}' {
            prev.is_some_and(|p| p != '\n')
        } else if is_joiner(c) {
            let next = chars.get(i + 1).map(|n| n.1);
            plain_neighbor(prev) || plain_neighbor(next)
        } else {
            false
        };
        if hidden {
            out.push(at);
        }
        i += 1;
    }
    out
}

/// Whether `s` has a hidden character.
#[must_use]
pub fn any(s: &str) -> bool {
    // Every hidden character is outside ASCII, so most text skips the walk.
    !s.is_ascii() && !positions(s).is_empty()
}

/// The distinct hidden characters of `s`, in order of first appearance,
/// as `U+XXXX`.
#[must_use]
pub fn code_points(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for at in positions(s) {
        let name = s[at..].chars().next().map(name).unwrap_or_default();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// `U+XXXX` for `c`.
#[must_use]
pub fn name(c: char) -> String {
    format!("U+{:04X}", u32::from(c))
}

/// A piece of text: plain, or one hidden character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Hidden(char),
}

/// Passes `s` to `f` piece by piece, each hidden character on its own.
pub fn split<'a>(s: &'a str, mut f: impl FnMut(Piece<'a>)) {
    let mut from = 0;
    for at in positions(s) {
        f(Piece::Text(&s[from..at]));
        if let Some(c) = s[at..].chars().next() {
            f(Piece::Hidden(c));
            from = at + c.len_utf8();
        }
    }
    f(Piece::Text(&s[from..]));
}

/// `s` with each hidden character written as `[U+XXXX]`.
#[must_use]
pub fn reveal(s: &str) -> std::borrow::Cow<'_, str> {
    if !any(s) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 16);
    split(s, |p| match p {
        Piece::Text(t) => out.push_str(t),
        Piece::Hidden(c) => {
            out.push('[');
            out.push_str(&name(c));
            out.push(']');
        }
    });
    std::borrow::Cow::Owned(out)
}

/// Marks, in place, each object with `untrusted_content` whose text has a
/// hidden character with `"hidden_characters": true`. Nested objects with
/// their own `untrusted_content` answer for themselves; the text itself
/// is left as it is.
pub fn mark(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            if m.get("untrusted_content") == Some(&Value::Bool(true))
                && m.values().any(own_text_hidden)
            {
                m.insert("hidden_characters".into(), Value::Bool(true));
            }
            m.values_mut().for_each(mark);
        }
        Value::Array(items) => items.iter_mut().for_each(mark),
        _ => {}
    }
}

/// Whether `v`, as part of an object's own text, has a hidden character.
fn own_text_hidden(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::String(s) => any(s),
        Value::Array(items) => items.iter().any(own_text_hidden),
        Value::Object(m) => {
            m.get("untrusted_content") != Some(&Value::Bool(true))
                && m.values().any(own_text_hidden)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_agent_19_served_text_is_marked_where_it_hides_characters() {
        let mut v = serde_json::json!({
            "items": [
                {"untrusted_content": true, "origin": "member", "body": "ig\u{200b}nore"},
                {"untrusted_content": true, "origin": "member", "body": "fine"},
                // Nested text counts for its holder unless it's marked itself.
                {"untrusted_content": true, "title": "ok",
                 "annotations": [{"message": "a\u{202e}b"}],
                 "comment": {"untrusted_content": true, "body": "x\u{e0041}"}},
                // Unmarked objects are Git content or Slath's own text.
                {"message": "commit\u{202e}"},
            ]
        });
        mark(&mut v);
        let items = v["items"].as_array().unwrap();
        assert_eq!(items[0]["hidden_characters"], true);
        assert_eq!(items[0]["body"], "ig\u{200b}nore");
        assert!(items[1].get("hidden_characters").is_none());
        assert_eq!(items[2]["hidden_characters"], true);
        assert_eq!(items[2]["comment"]["hidden_characters"], true);
        assert!(items[3].get("hidden_characters").is_none());
        let mut clean = serde_json::json!({"untrusted_content": true,
            "c": {"untrusted_content": true, "body": "x\u{200b}y"}});
        mark(&mut clean);
        assert!(clean.get("hidden_characters").is_none());
        assert_eq!(clean["c"]["hidden_characters"], true);
    }

    /// The corpus: each text with the hidden characters it must report.
    const CORPUS: &[(&str, &[&str])] = &[
        ("plain ASCII", &[]),
        ("Grüße, ünïcödé", &[]),
        // Bidi overrides, embeddings, isolates, and marks.
        ("access\u{202e}level", &["U+202E"]),
        (
            "a\u{202a}b\u{202b}c\u{202c}d\u{202d}e",
            &["U+202A", "U+202B", "U+202C", "U+202D"],
        ),
        (
            "x\u{2066}y\u{2067}z\u{2068}w\u{2069}",
            &["U+2066", "U+2067", "U+2068", "U+2069"],
        ),
        (
            "left\u{200e}right\u{200f}arabic\u{061c}",
            &["U+200E", "U+200F", "U+061C"],
        ),
        // Zero-width and invisible characters.
        ("ign\u{200b}ore", &["U+200B"]),
        (
            "word\u{2060}joiner\u{2061}\u{2062}\u{2063}\u{2064}",
            &["U+2060", "U+2061", "U+2062", "U+2063", "U+2064"],
        ),
        ("mongolian\u{180e}space", &["U+180E"]),
        // A byte order mark only at the start of a line is fine.
        ("\u{feff}first line", &[]),
        ("one\n\u{feff}two", &[]),
        ("mid\u{feff}dle", &["U+FEFF"]),
        // Joiners next to ASCII, whitespace, or an edge are hidden ...
        ("ig\u{200d}nore", &["U+200D"]),
        ("\u{200c}start", &["U+200C"]),
        ("end \u{200d}", &["U+200D"]),
        // ... but not inside scripts and emoji that use them.
        (
            "\u{0645}\u{06cc}\u{200c}\u{062e}\u{0648}\u{0627}\u{0647}\u{0645}",
            &[],
        ),
        ("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", &[]),
        ("\u{0915}\u{094d}\u{200d}\u{0937}", &[]),
        // Tag characters smuggle ASCII ("hi") ...
        ("say\u{e0068}\u{e0069}", &["U+E0068", "U+E0069"]),
        (
            "\u{e0001}\u{e0065}\u{e006e}",
            &["U+E0001", "U+E0065", "U+E006E"],
        ),
        // ... but a flag's tag sequence is an emoji.
        (
            "England \u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}!",
            &[],
        ),
        // A black flag followed by smuggled tags without the end is hidden.
        ("\u{1f3f4}\u{e0068}\u{e0069}", &["U+E0068", "U+E0069"]),
        // A flag sequence longer than any flag isn't one.
        (
            "\u{1f3f4}\u{e0061}\u{e0062}\u{e0063}\u{e0064}\u{e0065}\u{e0066}\u{e0067}\u{e007f}",
            &[
                "U+E0061", "U+E0062", "U+E0063", "U+E0064", "U+E0065", "U+E0066", "U+E0067",
                "U+E007F",
            ],
        ),
        // Characters that are visible or ordinary stay unreported.
        (
            "soft\u{00ad}hyphen, no\u{00a0}break, thin\u{2009}space",
            &[],
        ),
        ("emoji \u{2764}\u{fe0f}", &[]),
    ];

    #[test]
    fn conf_agent_19_hidden_character_corpus() {
        for (text, expected) in CORPUS {
            assert_eq!(&code_points(text), expected, "{text:?}");
            assert_eq!(any(text), !expected.is_empty(), "{text:?}");
        }
    }

    #[test]
    fn repeated_characters_are_named_once_and_each_is_revealed() {
        let s = "a\u{200b}b\u{200b}c";
        assert_eq!(code_points(s), ["U+200B"]);
        assert_eq!(positions(s).len(), 2);
        assert_eq!(reveal(s), "a[U+200B]b[U+200B]c");
    }

    #[test]
    fn reveal_leaves_clean_text_borrowed() {
        assert!(matches!(reveal("plain"), std::borrow::Cow::Borrowed(_)));
        assert_eq!(reveal("x\u{202e}y"), "x[U+202E]y");
        assert_eq!(
            reveal("\u{1f3f4}\u{e0067}\u{e0062}\u{e007f}"),
            "\u{1f3f4}\u{e0067}\u{e0062}\u{e007f}"
        );
    }
}
