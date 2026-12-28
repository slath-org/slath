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
    hides_signed_tokens: bool,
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

    /// From now on also hides everything that has the form of a signed
    /// token, since the job can get some that nobody here has seen before.
    pub fn hide_signed_tokens(&mut self) {
        self.hides_signed_tokens = true;
    }

    /// A line of the log without the secrets in it. Slath's own tokens are
    /// always hidden, since a job can get some while it runs.
    #[must_use]
    pub fn mask(&self, line: &str) -> String {
        // All matches count, also those that overlap, so that no end of a
        // secret is left over.
        let mut found: Vec<(usize, usize)> = match &self.search {
            Some(search) => {
                let found = search.find_overlapping_iter(line);
                found.map(|m| (m.start(), m.end())).collect()
            }
            None if self.patterns.is_empty() => Vec::new(),
            // Better no log than one with secrets.
            None => return HIDDEN.to_owned(),
        };
        if self.hides_signed_tokens {
            found.extend(signed_tokens(line));
        }
        found.extend(slath_tokens(line));
        found.sort_unstable();
        let mut hidden: Vec<(usize, usize)> = Vec::new();
        for (start, end) in found {
            match hidden.last_mut() {
                Some((_, last)) if start <= *last => *last = end.max(*last),
                _ => hidden.push((start, end)),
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

/// Where a line has JSON Web Tokens: a header and claims, both Base64 of
/// JSON objects, and a signature.
fn signed_tokens(line: &str) -> impl Iterator<Item = (usize, usize)> {
    const OBJECT: &str = "eyJ";
    let length = |text: &str| {
        let is_part = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        text.bytes().take_while(|b| is_part(*b)).count()
    };
    line.match_indices(OBJECT).filter_map(move |(start, _)| {
        let header = start + length(&line[start..]);
        let claims = line[header..].strip_prefix('.')?;
        let claims = claims.starts_with(OBJECT).then(|| length(claims))?;
        let signature = line[header + 1 + claims..].strip_prefix('.')?;
        let end = header + claims + 2 + length(signature);
        Some((start, end))
    })
}

/// Where a line has tokens of a Slath server: `slath_`, three letters for
/// what it can do, and 49 random letters and digits.
fn slath_tokens(line: &str) -> impl Iterator<Item = (usize, usize)> {
    const PREFIX: &str = "slath_";
    line.match_indices(PREFIX).filter_map(|(start, _)| {
        let (kind, rest) = line[start + PREFIX.len()..].split_once('_')?;
        let random = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
        let end = start + PREFIX.len() + kind.len() + 1 + random;
        (kind.len() == 3 && random >= 49).then_some((start, end))
    })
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

    #[test]
    fn conf_ci_19_slath_tokens_are_always_hidden() {
        let token = format!("slath_tsk_{}", "aB3".repeat(17));
        let m = Masker::default();
        let line = format!("push to https://x:{token}@example.org, {token}");
        assert_eq!(m.mask(&line), "push to https://x:***@example.org, ***");
        for line in [
            "slath_tsk_ and slath_tsk_abc",
            "slath_task_token slath_",
            &token[..40],
            "slath_ü_ä",
        ] {
            assert_eq!(m.mask(line), line);
        }
    }

    #[test]
    fn conf_ci_16_signed_tokens_are_hidden_if_the_job_can_get_some() {
        let token = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJyZXBvIn0.c2ln-bmF0_dXJl";
        let line = format!("curl -H 'x: {token}' ?t={token}&a=1");
        let mut masker = Masker::default();
        assert_eq!(masker.mask(&line), line);
        masker.hide_signed_tokens();
        assert_eq!(masker.mask(&line), "curl -H 'x: ***' ?t=***&a=1");
        masker.add(["hunter22"]);
        assert_eq!(masker.mask(&format!("hunter22 {token}")), "*** ***");
        // Neither of these is one.
        for line in [
            "eyJhbGciOiJSUzI1NiJ9",
            "eyJhbGciOiJSUzI1NiJ9.",
            "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJyZXBvIn0",
            "eyJhbGciOiJSUzI1NiJ9.c2ln.c2ln",
            "x.y.z eyJ ä.eyJ",
        ] {
            assert_eq!(masker.mask(line), line);
        }
    }
}
