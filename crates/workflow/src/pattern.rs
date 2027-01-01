// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Patterns for the names of branches, tags, and files.
//!
//! `*` stands for anything within a directory, `**` across directories,
//! `[a-z]` for one of these characters. `?` makes the character before it
//! optional, and `+` lets it repeat: they aren't the wildcards of a shell.

/// One pattern, matched in time proportional to its length and the name's.
#[derive(Debug, Clone)]
pub struct Pattern {
    steps: Vec<Step>,
    /// The characters every match starts with. Most names differ from most
    /// patterns right there.
    start: String,
}

/// How much matching may still cost, in places of a pattern looked at.
/// Patterns and the names of files both come from whoever pushes.
#[derive(Debug)]
pub(crate) struct Work(pub usize);

/// Matching would have cost more than allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TooMuchWork;

impl Work {
    fn take(&mut self, places: usize) -> Result<(), TooMuchWork> {
        self.0 = self.0.checked_sub(places).ok_or(TooMuchWork)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
enum Step {
    One(Class),
    Optional(Class),
    Repeated(Class),
    /// `*`
    Name,
    /// `**`
    Path,
    /// Goes on with the next step or behind the two that follow, so `**/`
    /// also matches no directory at all.
    Fork,
}

/// The characters one place allows, as ranges.
type Class = Vec<(char, char)>;

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.is_empty() {
            return Err("a pattern can’t be empty".into());
        }
        let mut steps = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let step = match c {
                '*' if chars.next_if_eq(&'*').is_some() => {
                    if chars.next_if_eq(&'/').is_some() {
                        steps.extend([Step::Fork, Step::Path]);
                        Step::One(vec![('/', '/')])
                    } else {
                        Step::Path
                    }
                }
                '*' => Step::Name,
                '[' => Step::One(class(&mut chars)?),
                '?' | '+' => {
                    let Some(Step::One(class)) = steps.pop() else {
                        return Err(format!("`{c}` has to follow the character it applies to"));
                    };
                    if c == '?' {
                        Step::Optional(class)
                    } else {
                        Step::Repeated(class)
                    }
                }
                '\\' => {
                    let c = chars.next().ok_or("`\\` has to stand before a character")?;
                    Step::One(vec![(c, c)])
                }
                _ => Step::One(vec![(c, c)]),
            };
            steps.push(step);
        }
        let start = steps.iter().map_while(|step| match step {
            Step::One(class) => match class[..] {
                [(from, to)] if from == to => Some(from),
                _ => None,
            },
            _ => None,
        });
        let start = start.collect();
        Ok(Self { steps, start })
    }

    pub fn matches(&self, name: &str) -> bool {
        self.matches_within(name, &mut Work(usize::MAX)) == Ok(true)
    }

    fn matches_within(&self, name: &str, work: &mut Work) -> Result<bool, TooMuchWork> {
        work.take(1)?;
        let Some(rest) = name.strip_prefix(&self.start) else {
            return Ok(false);
        };
        // Which steps the name read so far can have reached; the one after
        // the last is the end.
        let mut reached = Reached::new(self.steps.len() + 1);
        let mut next = Reached::new(self.steps.len() + 1);
        self.reach(self.start.chars().count(), &mut reached);
        for c in rest.chars() {
            work.take(reached.steps.len())?;
            for i in reached.steps.drain(..) {
                reached.is_in[i] = false;
                let (stay, go_on) = match self.steps.get(i) {
                    Some(Step::One(class) | Step::Optional(class)) => (false, contains(class, c)),
                    Some(Step::Repeated(class)) => (contains(class, c), contains(class, c)),
                    Some(Step::Name) => (c != '/', false),
                    Some(Step::Path) => (true, false),
                    Some(Step::Fork) | None => (false, false),
                };
                if stay {
                    self.reach(i, &mut next);
                }
                if go_on {
                    self.reach(i + 1, &mut next);
                }
            }
            std::mem::swap(&mut reached, &mut next);
            if reached.steps.is_empty() {
                return Ok(false);
            }
        }
        Ok(reached.is_in[self.steps.len()])
    }

    /// Marks a step, and those after it that need no character.
    fn reach(&self, step: usize, reached: &mut Reached) {
        reached.open.push(step);
        while let Some(i) = reached.open.pop() {
            if std::mem::replace(&mut reached.is_in[i], true) {
                continue;
            }
            reached.steps.push(i);
            match self.steps.get(i) {
                Some(Step::Optional(_) | Step::Name | Step::Path) => reached.open.push(i + 1),
                Some(Step::Fork) => reached.open.extend([i + 1, i + 3]),
                Some(Step::One(_) | Step::Repeated(_)) | None => {}
            }
        }
    }
}

/// A set of steps.
struct Reached {
    steps: Vec<usize>,
    is_in: Vec<bool>,
    /// Those still to be marked; empty in between.
    open: Vec<usize>,
}

impl Reached {
    fn new(size: usize) -> Self {
        Self {
            steps: Vec::new(),
            is_in: vec![false; size],
            open: Vec::new(),
        }
    }
}

fn contains(class: &Class, c: char) -> bool {
    class.iter().any(|(from, to)| (*from..=*to).contains(&c))
}

fn class(chars: &mut impl Iterator<Item = char>) -> Result<Class, String> {
    let mut inside = Vec::new();
    loop {
        match chars.next() {
            Some(']') if !inside.is_empty() => break,
            Some(c) if c != ']' => inside.push(c),
            _ => return Err("`[` needs characters and a closing `]`".into()),
        }
    }
    let mut class = Vec::new();
    let mut rest = &inside[..];
    while let [from, after @ ..] = rest {
        let (to, after) = match after {
            ['-', to, after @ ..] => (to, after),
            _ => (from, after),
        };
        if from > to {
            return Err(format!("the range `{from}-{to}` is the wrong way round"));
        }
        class.push((*from, *to));
        rest = after;
    }
    Ok(class)
}

/// Which names start a run.
#[derive(Debug, Clone)]
pub enum Filter {
    /// The last pattern that matches decides; `true` is one after a `!`.
    Only(Vec<(bool, Pattern)>),
    Except(Vec<Pattern>),
}

impl Filter {
    pub fn allows(&self, name: &str) -> bool {
        self.allows_within(name, &mut Work(usize::MAX)) == Ok(true)
    }

    pub(crate) fn allows_within(&self, name: &str, work: &mut Work) -> Result<bool, TooMuchWork> {
        match self {
            Self::Only(patterns) => {
                for (negated, pattern) in patterns.iter().rev() {
                    if pattern.matches_within(name, work)? {
                        return Ok(!negated);
                    }
                }
                Ok(false)
            }
            Self::Except(patterns) => {
                for pattern in patterns {
                    if pattern.matches_within(name, work)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The examples of GitHub's documentation, and what they leave open.
    #[test]
    fn patterns_match_as_on_github() {
        for (pattern, matching, others) in [
            ("feature/*", "feature/a feature/", "feature/a/b feature"),
            ("feature/**", "feature/a feature/a/b", "feature"),
            ("*", "main v1.0", "a/b"),
            ("**", "main a/b", ""),
            ("*feature", "my-feature feature", "a/feature features"),
            ("v2*", "v2 v2.0 v2-x", "v1 v2/a"),
            (
                "v[12].[0-9]+.[0-9]+",
                "v1.10.1 v2.0.0",
                "v3.0.0 v1.1 v1.a.0",
            ),
            ("*.jsx?", "page.js page.jsx", "page.jsxx js/page.js"),
            ("**.js", "index.js js/index.js", "index.jsx"),
            ("docs/*", "docs/a.md", "docs/a/b.md"),
            ("docs/**", "docs/a.md docs/a/b.md", "other/docs/a.md"),
            (
                "docs/**/*.md",
                "docs/a.md docs/a/b.md docs/a/b/c.md",
                "docs/a.txt",
            ),
            (
                "**/docs/**",
                "docs/a.md x/docs/a.md x/y/docs/a.md",
                "xdocs/a.md",
            ),
            ("**/README.md", "README.md js/README.md", "js/xREADME.md"),
            ("**/*src/**", "a/src/app.js my-src/code/js/app.js", "src"),
            ("**/*-post.md", "my-post.md path/their-post.md", "post.md"),
            (
                "**/migrate-*.sql",
                "migrate-10909.sql db/migrate-v1.0.sql",
                "a.sql",
            ),
            (r"\*x", "*x", "ax"),
            ("ü+", "ü üü", "u"),
        ] {
            let parsed = Pattern::parse(pattern).unwrap();
            for name in matching.split_whitespace() {
                assert!(parsed.matches(name), "{pattern} should match {name}");
            }
            for name in others.split_whitespace() {
                assert!(!parsed.matches(name), "{pattern} shouldn't match {name}");
            }
        }
    }

    #[test]
    fn broken_patterns_say_what_is_wrong() {
        for (pattern, problem) in [
            ("", "can’t be empty"),
            ("*?", "has to follow the character"),
            ("+a", "has to follow the character"),
            ("a++", "has to follow the character"),
            ("[ab", "closing"),
            ("[]", "closing"),
            ("[z-a]", "wrong way round"),
            ("a\\", "before a character"),
        ] {
            let error = Pattern::parse(pattern).map(|_| ()).unwrap_err();
            assert!(error.contains(problem), "{pattern}: {error}");
        }
    }

    #[test]
    fn a_pattern_cannot_take_forever() {
        let pattern = Pattern::parse(&"**a+".repeat(200)).unwrap();
        assert!(!pattern.matches(&format!("{}b", "a".repeat(2000))));
        assert!(pattern.matches(&"a".repeat(2000)));
    }

    #[test]
    fn the_last_matching_pattern_decides() {
        let pattern = |text| Pattern::parse(text).unwrap();
        let only = Filter::Only(vec![
            (false, pattern("releases/**")),
            (true, pattern("releases/**-alpha")),
            (false, pattern("releases/1-alpha")),
        ]);
        assert!(only.allows("releases/10"));
        assert!(!only.allows("releases/2-alpha"));
        assert!(only.allows("releases/1-alpha"));
        assert!(!only.allows("main"));
        let except = Filter::Except(vec![pattern("docs/**")]);
        assert!(!except.allows("docs/a.md"));
        assert!(except.allows("src/a.rs"));
    }
}
