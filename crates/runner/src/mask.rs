// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Hides secrets in logs. This catches accidents, such as a tool that
//! prints its settings. A step that wants to give a secret away can always
//! change it first.

use std::collections::BTreeSet;
use std::fmt;

use aho_corasick::AhoCorasick;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;

/// Shorter ones would hide half of the log, and tell what they are by
/// where that happens.
pub const MIN_CHARS: usize = 4;

/// A piece of Base64 this short could be anything.
const MIN_ENCODED: usize = 8;

const HIDDEN: &str = "***";

/// Knows the secrets of a job, also in the forms that tools print.
#[derive(Default)]
pub struct Masker {
    patterns: BTreeSet<String>,
    search: Option<AhoCorasick>,
}

impl fmt::Debug for Masker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Masker({} patterns)", self.patterns.len())
    }
}

impl Masker {
    /// Hides these from now on. Of a secret with several lines, each line is
    /// hidden, since a log comes in lines. Returns whether all of them are
    /// long enough for that.
    pub fn add<'a>(&mut self, secrets: impl IntoIterator<Item = &'a str>) -> bool {
        let before = self.patterns.len();
        let mut all = true;
        for secret in secrets {
            let lines = secret.split(['\n', '\r']).map(str::trim);
            for line in lines.filter(|line| !line.is_empty()) {
                if line.chars().count() < MIN_CHARS {
                    all = false;
                } else {
                    self.patterns.extend(forms(line));
                }
            }
            self.patterns.extend(encoded(secret.as_bytes()));
        }
        if self.patterns.len() > before {
            // It fails only for more text than any job has.
            self.search = AhoCorasick::new(&self.patterns).ok();
        }
        all
    }

    /// A line of the log without the secrets in it.
    #[must_use]
    pub fn mask(&self, line: &str) -> String {
        let Some(search) = &self.search else {
            // Better no log than one with secrets.
            let hides = !self.patterns.is_empty();
            return if hides { HIDDEN } else { line }.to_owned();
        };
        // All matches count, also those that overlap, so that no end of a
        // secret is left over.
        let mut hidden: Vec<(usize, usize)> = Vec::new();
        let mut found: Vec<_> = search.find_overlapping_iter(line).collect();
        found.sort_unstable_by_key(|m| m.start());
        for m in found {
            match hidden.last_mut() {
                Some((_, end)) if m.start() <= *end => *end = m.end().max(*end),
                _ => hidden.push((m.start(), m.end())),
            }
        }
        let mut masked = String::with_capacity(line.len());
        let mut from = 0;
        for (start, end) in hidden {
            masked.push_str(&line[from..start]);
            masked.push_str(HIDDEN);
            from = end;
        }
        masked.push_str(&line[from..]);
        masked
    }
}

/// How a line of a secret may appear: as it is, in a URL, in JSON, and in
/// Base64.
fn forms(line: &str) -> impl Iterator<Item = String> {
    let mut in_url = String::new();
    for byte in line.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            in_url.push(char::from(byte));
        } else {
            in_url.push_str(&format!("%{byte:02X}"));
        }
    }
    let in_json = line.replace('\\', "\\\\").replace('"', "\\\"");
    let forms = [line.to_owned(), in_url.to_lowercase(), in_url, in_json];
    forms
        .into_iter()
        .filter(|form| form.chars().count() >= MIN_CHARS)
        .chain(encoded(line.as_bytes()))
}

/// The parts of a secret's Base64 that are the same whatever stands before
/// and after it, as in the header `Authorization: Basic`.
fn encoded(secret: &[u8]) -> impl Iterator<Item = String> {
    (0..3).flat_map(move |skipped| {
        let rest = secret.get(skipped..).unwrap_or_default();
        let whole = &rest[..rest.len() - rest.len() % 3];
        let standard = STANDARD_NO_PAD.encode(whole);
        let for_urls = standard.replace('+', "-").replace('/', "_");
        let both = [standard, for_urls].into_iter();
        both.filter(|text| text.len() >= MIN_ENCODED)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use base64::engine::general_purpose::{STANDARD, URL_SAFE};
    use proptest::prelude::*;

    use super::*;

    fn masker(secrets: &[&str]) -> Masker {
        let mut masker = Masker::default();
        assert!(masker.add(secrets.iter().copied()));
        masker
    }

    #[test]
    fn conf_ci_04_secrets_are_hidden_wherever_they_stand() {
        let m = masker(&["hunter22", "abcdef", "defghi", "some\r\nlines here\n"]);
        for (line, masked) in [
            ("nothing here", "nothing here"),
            ("hunter22", "***"),
            ("a hunter22, hunter22hunter22.", "a ***, ***."),
            // One ends where the other starts.
            ("xabcdefghiy", "x***y"),
            ("  lines here ü", "  *** ü"),
        ] {
            assert_eq!(m.mask(line), masked);
        }
        assert_eq!(Masker::default().mask("hunter22"), "hunter22");
        assert!(!format!("{m:?}").contains("hunter"));
    }

    #[test]
    fn conf_ci_04_secrets_are_hidden_in_the_forms_that_tools_print() {
        let secret = "p\"ä/ss w\\ord+1";
        let m = masker(&[secret]);
        let json = "{\"password\": \"p\\\"ä/ss w\\\\ord+1\"}";
        assert_eq!(m.mask(json), "{\"password\": \"***\"}");
        let url = "https://x:p%22%C3%A4%2Fss%20w%5Cord%2B1@example.org";
        assert_eq!(m.mask(url), "https://x:***@example.org");
        assert_eq!(m.mask(&url.to_lowercase()), "https://x:***@example.org");
    }

    #[test]
    fn conf_ci_04_short_secrets_cannot_be_hidden() {
        let mut m = Masker::default();
        assert!(!m.add(["abc"]));
        assert!(!m.add(["long enough\nabc"]));
        assert!(m.add(["", "\n"]));
        assert_eq!(m.mask("abc, long enough"), "abc, ***");
    }

    proptest! {
        /// Whatever stands around it, at most the ends of the encoded secret
        /// show, which are less than a character of it each.
        #[test]
        fn conf_ci_04_secrets_are_hidden_in_base64(
            before in "[ -~]{0,20}", secret in "[!-~]{12,60}", after in "[ -~]{0,20}",
        ) {
            let m = masker(&[&secret]);
            let whole = format!("{before}{secret}{after}");
            let first = before.len().div_ceil(3) * 4;
            let last = (before.len() + secret.len()) / 3 * 4;
            for encoded in [STANDARD.encode(&whole), URL_SAFE.encode(&whole)] {
                let expected = format!("{}***{}", &encoded[..first], &encoded[last..]);
                prop_assert_eq!(m.mask(&encoded), expected);
            }
        }
    }
}
