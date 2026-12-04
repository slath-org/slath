// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review tiers: how much review a change needs, chosen from facts about
//! it. A branch protection lists tiers, most demanding first; the entry
//! `standard` stands for the protection's own requirements. Tiers above it
//! raise what a change needs and match when any of their conditions holds;
//! tiers below it lower it and match only when all of them hold, so a
//! raising tier catches more and a lowering one less. Only raising tiers
//! may look at reported statuses: a claim can raise a tier, never lower it.
//!
//! This module holds the tiers, their validation, the line syntax of the
//! protection form, and the selection. Nothing here does IO: the caller
//! works out what holds for a change ([`Signals`]).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// The entry for the protection's own requirements.
pub const STANDARD: &str = "standard";
/// Most tiers in one protection rule, `standard` not counted.
pub const MAX_TIERS: usize = 10;
/// Most values in one condition or list of checks.
pub const MAX_VALUES: usize = 20;
/// Most approvals a tier can need.
pub const MAX_APPROVALS: u8 = 20;

/// The facts a `changes` condition can name; any other name is a path
/// class.
pub const FACTS: [&str; 9] = [
    "sensitive_paths",
    "outside_scope",
    "dependencies",
    "deleted_tests",
    "added_binaries",
    "mode_changes",
    "hidden_characters",
    "secrets",
    "bot_sign_offs",
];

/// The facts that keep a tier without people from applying.
pub const NEEDS_PEOPLE: [&str; 3] = ["sensitive_paths", "outside_scope", "hidden_characters"];

/// Kinds of author of a merge request, for `by`.
pub const AUTHOR_KINDS: [&str; 5] = [
    "person",
    "bot",
    "work_order",
    "outside_contributor",
    "first_time_contributor",
];

/// A required check of a tier: its context and, optionally, whose
/// statuses count (as the protection's required checks; user IDs in
/// storage, names in the form and the API).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub context: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reporters: Vec<String>,
}

/// One tier, or the `standard` marker (a name and nothing else).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Tier {
    pub name: String,
    /// Facts and path classes; any of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    /// Path classes that every changed path is in one of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// Kinds of author ([`AUTHOR_KINDS`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<String>,
    /// Status contexts reported as failing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reported: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_over: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_at_most: Option<u32>,
    /// `None` only for `standard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub every_file_viewed: bool,
    /// The owners of every touched area approve.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owners: bool,
    /// The accountable person reviews a bot's work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accountable_review: bool,
}

impl Tier {
    /// Whether this is the `standard` marker.
    #[must_use]
    pub fn is_standard(&self) -> bool {
        self.name == STANDARD
    }

    fn has_condition(&self) -> bool {
        !self.changes.is_empty()
            || !self.only.is_empty()
            || !self.by.is_empty()
            || !self.reported.is_empty()
            || self.lines_over.is_some()
            || self.lines_at_most.is_some()
    }

    /// The path classes its conditions name.
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.changes
            .iter()
            .filter(|c| !FACTS.contains(&c.as_str()))
            .chain(&self.only)
            .map(String::as_str)
    }
}

/// The tiers with `standard` in its place. When the list doesn't name it,
/// it goes before the first tier that needs fewer approvals than the
/// protection's `required_approvals` (last when none does), so a list of
/// only lowering or only raising tiers needs no `standard` line. Empty
/// when there are no tiers.
#[must_use]
pub fn ordered(tiers: &[Tier], required_approvals: u8) -> Vec<Tier> {
    if tiers.is_empty() {
        return Vec::new();
    }
    let mut out = tiers.to_vec();
    if !out.iter().any(Tier::is_standard) {
        let at = out
            .iter()
            .position(|t| t.approvals.is_some_and(|k| k < required_approvals))
            .unwrap_or(out.len());
        out.insert(
            at,
            Tier {
                name: STANDARD.to_owned(),
                ..Tier::default()
            },
        );
    }
    out
}

/// A tier list that can't be saved, with the form's line (1-based) when
/// the error belongs to one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierError {
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for TierError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(n) => write!(f, "Line {n}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

fn err(line: Option<usize>, message: impl Into<String>) -> TierError {
    TierError {
        line,
        message: message.into(),
    }
}

/// Whether `s` is a tier or path class name: 1–40 of `a-z`, `0-9`, `-`,
/// starting with a letter.
#[must_use]
pub fn valid_name(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Checks a list as a protection rule with `required_approvals` would
/// store it. Contexts and reporters are the caller's to check.
///
/// # Errors
///
/// The first problem found, naming the tier.
pub fn validate(tiers: &[Tier], required_approvals: u8) -> Result<(), TierError> {
    if tiers.iter().filter(|t| !t.is_standard()).count() > MAX_TIERS {
        return Err(err(None, format!("Use at most {MAX_TIERS} tiers.")));
    }
    let mut seen = BTreeSet::new();
    let mut above = true;
    let list = ordered(tiers, required_approvals);
    for t in &list {
        if !seen.insert(t.name.as_str()) {
            return Err(err(None, format!("{} is named twice.", t.name)));
        }
        if t.is_standard() {
            if t.has_condition()
                || t.approvals.is_some()
                || !t.checks.is_empty()
                || t.every_file_viewed
                || t.owners
                || t.accountable_review
            {
                return Err(err(
                    None,
                    "standard stands for the protection's own requirements; give it nothing else.",
                ));
            }
            above = false;
            continue;
        }
        let n = &t.name;
        if !valid_name(n) {
            return Err(err(
                None,
                format!(
                    "“{n}” isn't a tier name: use up to 40 of a-z, 0-9, and -, starting with a letter."
                ),
            ));
        }
        if !t.has_condition() {
            return Err(err(None, format!("{n} needs a condition.")));
        }
        let Some(approvals) = t.approvals else {
            return Err(err(None, format!("{n} needs a number of approvals.")));
        };
        if approvals > MAX_APPROVALS {
            return Err(err(
                None,
                format!("{n}: use a number of approvals from 0 to {MAX_APPROVALS}."),
            ));
        }
        if !above && !t.reported.is_empty() {
            return Err(err(
                None,
                format!(
                    "{n} is below standard, so it can't use reported statuses: a claim may raise a tier, never lower it."
                ),
            ));
        }
        for c in t.changes.iter().chain(&t.only) {
            if !FACTS.contains(&c.as_str()) && !valid_name(c) {
                return Err(err(
                    None,
                    format!("{n}: “{c}” is neither a fact nor a path class name."),
                ));
            }
        }
        for c in &t.only {
            if FACTS.contains(&c.as_str()) && !valid_name(c) {
                return Err(err(
                    None,
                    format!("{n}: only takes path classes, not “{c}”."),
                ));
            }
        }
        if let Some(k) = t.by.iter().find(|k| !AUTHOR_KINDS.contains(&k.as_str())) {
            return Err(err(
                None,
                format!(
                    "{n}: “{k}” isn't a kind of author: use {}.",
                    AUTHOR_KINDS.join(", ")
                ),
            ));
        }
        let lists = [
            t.changes.len(),
            t.only.len(),
            t.by.len(),
            t.reported.len(),
            t.checks.len(),
        ];
        if lists.iter().any(|l| *l > MAX_VALUES) {
            return Err(err(
                None,
                format!("{n}: use at most {MAX_VALUES} values in a clause."),
            ));
        }
    }
    // Most demanding first: no tier needs fewer approvals than one below.
    let needs = |t: &Tier| t.approvals.unwrap_or(required_approvals);
    for (i, t) in list.iter().enumerate() {
        if let Some(b) = list[i + 1..].iter().find(|b| needs(b) > needs(t)) {
            return Err(err(
                None,
                format!(
                    "{} needs fewer approvals than {} below it: list the most demanding tier first.",
                    t.name, b.name
                ),
            ));
        }
    }
    Ok(())
}

/// What holds for one change (or a revision reviewed as a whole).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    /// The facts of [`FACTS`] it has, or that a limit kept from being
    /// checked.
    pub facts: BTreeSet<String>,
    /// For each changed path (a rename: old and new), the path classes it's
    /// in.
    pub paths: Vec<BTreeSet<String>>,
    /// The kinds of its merge request's author ([`AUTHOR_KINDS`]).
    pub by: BTreeSet<String>,
    /// Added plus deleted lines.
    pub lines: u64,
    /// Contexts whose latest counting status on its commit is a failure or
    /// an error.
    pub failing: BTreeSet<String>,
}

impl Signals {
    fn touches(&self, name: &str) -> bool {
        if FACTS.contains(&name) {
            self.facts.contains(name)
        } else {
            self.paths.iter().any(|p| p.contains(name))
        }
    }

    fn only(&self, classes: &[String]) -> bool {
        !self.paths.is_empty()
            && self
                .paths
                .iter()
                .all(|p| classes.iter().any(|c| p.contains(c)))
    }

    /// Whether a tier without people may apply to it.
    #[must_use]
    pub fn admits_no_review(&self) -> bool {
        !NEEDS_PEOPLE.iter().any(|f| self.facts.contains(*f))
    }
}

/// A condition of a tier that held, as `{condition, value}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub condition: &'static str,
    pub value: String,
}

/// The conditions of `t` that hold for `s`, and whether `t` matches
/// (`any`: one of them is enough; else all are needed).
fn conditions(t: &Tier, s: &Signals, any: bool) -> (bool, Vec<Reason>) {
    let mut held = Vec::new();
    let mut all = true;
    let mut check = |name: &'static str, values: Vec<String>, needed: bool| {
        if !needed {
            return;
        }
        if values.is_empty() {
            all = false;
        }
        held.extend(values.into_iter().map(|value| Reason {
            condition: name,
            value,
        }));
    };
    check(
        "changes",
        t.changes.iter().filter(|c| s.touches(c)).cloned().collect(),
        !t.changes.is_empty(),
    );
    check(
        "only",
        if s.only(&t.only) {
            vec![t.only.join(", ")]
        } else {
            Vec::new()
        },
        !t.only.is_empty(),
    );
    check(
        "by",
        t.by.iter().filter(|k| s.by.contains(*k)).cloned().collect(),
        !t.by.is_empty(),
    );
    check(
        "reported",
        t.reported
            .iter()
            .filter(|c| s.failing.contains(*c))
            .cloned()
            .collect(),
        !t.reported.is_empty(),
    );
    check(
        "lines_over",
        t.lines_over
            .filter(|n| s.lines > u64::from(*n))
            .map(|n| vec![n.to_string()])
            .unwrap_or_default(),
        t.lines_over.is_some(),
    );
    check(
        "lines_at_most",
        t.lines_at_most
            .filter(|n| s.lines <= u64::from(*n))
            .map(|n| vec![n.to_string()])
            .unwrap_or_default(),
        t.lines_at_most.is_some(),
    );
    let matches = if any { !held.is_empty() } else { all };
    (matches, held)
}

/// The tier of one change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// Its place in [`ordered`]: lower is more demanding.
    pub rank: usize,
    pub name: String,
    pub reasons: Vec<Reason>,
    /// A tier without people that matched but couldn't apply, by name,
    /// and why: `not_allowed` (the repository setting is off) or the fact
    /// that kept it ([`NEEDS_PEOPLE`]).
    pub passed_over: Option<(String, String)>,
}

/// The first tier of `tiers` (with `standard` in place) that matches `s`;
/// `None` without tiers. A tier needing no approvals applies only with
/// `allow_without_review` and when `s` admits it; otherwise selection goes
/// on down the list.
#[must_use]
pub fn select(
    tiers: &[Tier],
    required_approvals: u8,
    s: &Signals,
    allow_without_review: bool,
) -> Option<Selected> {
    let list = ordered(tiers, required_approvals);
    let mut above = true;
    let mut passed_over = None;
    for (rank, t) in list.iter().enumerate() {
        if t.is_standard() {
            above = false;
            // Standard applies once no tier above it matched; the tiers
            // below may still lower it.
            continue;
        }
        let (matches, reasons) = conditions(t, s, above);
        if !matches {
            continue;
        }
        if t.approvals == Some(0) {
            let why = if allow_without_review {
                NEEDS_PEOPLE
                    .iter()
                    .find(|f| s.facts.contains(**f))
                    .map(|f| (*f).to_owned())
            } else {
                Some("not_allowed".to_owned())
            };
            if let Some(why) = why {
                passed_over.get_or_insert((t.name.clone(), why));
                continue;
            }
        }
        return Some(Selected {
            rank,
            name: t.name.clone(),
            reasons,
            passed_over,
        });
    }
    let rank = list.iter().position(Tier::is_standard)?;
    Some(Selected {
        rank,
        name: STANDARD.to_owned(),
        reasons: Vec::new(),
        passed_over,
    })
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `N` from `N <word>`, `N <word>s`, or `no <word>s`.
fn count(s: &str, word: &str) -> Option<u32> {
    let (n, rest) = s.split_once(' ')?;
    let rest = rest.trim();
    if rest != word && rest.strip_suffix('s') != Some(word) {
        return None;
    }
    if n == "no" { Some(0) } else { n.parse().ok() }
}

/// Parses the form's lines: one tier per line, `name: clause; clause`,
/// and `standard` alone. Empty lines are skipped.
///
/// # Errors
///
/// The first line that doesn't parse, with its number.
pub fn parse(text: &str) -> Result<Vec<Tier>, TierError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = Some(i + 1);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, rest) = line.split_once(':').unwrap_or((line, ""));
        let mut t = Tier {
            name: name.trim().to_owned(),
            ..Tier::default()
        };
        for clause in rest.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            let (word, value) = clause.split_once(' ').unwrap_or((clause, ""));
            let value = value.trim();
            let lower = clause.to_ascii_lowercase();
            if lower == "every file viewed" {
                t.every_file_viewed = true;
                continue;
            }
            if lower == "needs accountable review" {
                t.accountable_review = true;
                continue;
            }
            if lower == "needs owners" {
                t.owners = true;
                continue;
            }
            if let Some(v) = lower.strip_prefix("needs ") {
                let Some(k) = count(v.trim(), "approval").and_then(|k| u8::try_from(k).ok()) else {
                    return Err(err(n, format!("“{clause}”: write “needs 2 approvals”.")));
                };
                t.approvals = Some(k);
                continue;
            }
            if let Some(v) = lower.strip_prefix("over ") {
                let Some(k) = count(v.trim(), "line") else {
                    return Err(err(n, format!("“{clause}”: write “over 400 lines”.")));
                };
                t.lines_over = Some(k);
                continue;
            }
            if let Some(v) = lower.strip_prefix("at most ") {
                let Some(k) = count(v.trim(), "line") else {
                    return Err(err(n, format!("“{clause}”: write “at most 50 lines”.")));
                };
                t.lines_at_most = Some(k);
                continue;
            }
            if !matches!(word, "changes" | "only" | "by" | "reported" | "checks") {
                return Err(err(
                    n,
                    format!(
                        "“{clause}” isn't a clause: use changes, only, by, reported, over N lines, at most N lines, needs N approvals, needs owners, needs accountable review, checks, or every file viewed."
                    ),
                ));
            }
            let list = split_list(value);
            if list.is_empty() {
                return Err(err(n, format!("“{clause}” needs a value.")));
            }
            match word {
                "changes" => t.changes = list,
                "only" => t.only = list,
                "by" => t.by = list,
                "reported" => t.reported = list,
                _ => {
                    t.checks = list
                        .iter()
                        .map(|c| match c.split_once(" by ") {
                            Some((ctx, who)) => Check {
                                context: ctx.trim().to_owned(),
                                reporters: who.split_whitespace().map(str::to_owned).collect(),
                            },
                            None => Check {
                                context: c.clone(),
                                reporters: Vec::new(),
                            },
                        })
                        .collect();
                }
            }
        }
        if t.is_standard() && !rest.trim().is_empty() {
            return Err(err(
                n,
                "standard stands for the protection's own requirements; write it alone on its line.",
            ));
        }
        if !t.is_standard() && t.approvals.is_none() {
            return Err(err(
                n,
                format!(
                    "{}: say how many approvals it needs (“needs 1 approval”).",
                    t.name
                ),
            ));
        }
        out.push(t);
    }
    Ok(out)
}

/// One tier as a line of the form ([`parse`] reads it back).
#[must_use]
pub fn format_line(t: &Tier) -> String {
    if t.is_standard() {
        return STANDARD.to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    for (word, list) in [
        ("changes", &t.changes),
        ("only", &t.only),
        ("by", &t.by),
        ("reported", &t.reported),
    ] {
        if !list.is_empty() {
            parts.push(format!("{word} {}", list.join(", ")));
        }
    }
    if let Some(k) = t.lines_over {
        parts.push(format!("over {k} lines"));
    }
    if let Some(k) = t.lines_at_most {
        parts.push(format!("at most {k} lines"));
    }
    let k = t.approvals.unwrap_or(0);
    parts.push(format!(
        "needs {k} {}",
        if k == 1 { "approval" } else { "approvals" }
    ));
    if !t.checks.is_empty() {
        let mut s = String::from("checks ");
        for (i, c) in t.checks.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            s.push_str(&c.context);
            if !c.reporters.is_empty() {
                let _ = write!(s, " by {}", c.reporters.join(" "));
            }
        }
        parts.push(s);
    }
    if t.owners {
        parts.push("needs owners".to_owned());
    }
    if t.accountable_review {
        parts.push("needs accountable review".to_owned());
    }
    if t.every_file_viewed {
        parts.push("every file viewed".to_owned());
    }
    format!("{}: {}", t.name, parts.join("; "))
}

/// The form's text for `tiers`.
#[must_use]
pub fn format(tiers: &[Tier]) -> String {
    tiers.iter().map(format_line).collect::<Vec<_>>().join("\n")
}

/// A reason in words, to follow "it": "changes migration", "changes only
/// docs", "is by a bot", "has a failing risk status", "changes over 400
/// lines", "changes at most 50 lines".
#[must_use]
pub fn describe(r: &Reason) -> String {
    match r.condition {
        "lines_over" => format!("changes over {} lines", r.value),
        "lines_at_most" => format!("changes at most {} lines", r.value),
        "only" => format!("changes only {}", r.value),
        "by" => match r.value.as_str() {
            "bot" => "is by a bot".to_owned(),
            "person" => "is by a person".to_owned(),
            "work_order" => "comes from a work order".to_owned(),
            "outside_contributor" => "is by an outside contributor".to_owned(),
            "first_time_contributor" => "is by a first-time contributor".to_owned(),
            other => format!("is by {other}"),
        },
        "reported" => format!("has a failing {} status", r.value),
        _ => format!("changes {}", r.value.replace('_', " ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn tier(name: &str, approvals: u8) -> Tier {
        Tier {
            name: name.to_owned(),
            approvals: Some(approvals),
            ..Tier::default()
        }
    }

    fn std_() -> Tier {
        Tier {
            name: STANDARD.to_owned(),
            ..Tier::default()
        }
    }

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    fn example() -> Vec<Tier> {
        parse(
            "high: changes dependencies, migration; reported risk; needs 2 approvals; checks security by sec-bot; every file viewed\nstandard\nbot-deps: by bot; only dependencies; needs 0 approvals\ndocs: only docs; at most 200 lines; needs 0 approvals",
        )
        .unwrap()
    }

    #[test]
    fn lines_read_back_as_written() {
        let t = example();
        assert_eq!(t.len(), 4);
        assert_eq!(t[0].changes, ["dependencies", "migration"]);
        assert_eq!(
            t[0].checks,
            [Check {
                context: "security".into(),
                reporters: vec!["sec-bot".into()]
            }]
        );
        assert!(t[0].every_file_viewed);
        assert!(t[1].is_standard());
        assert_eq!(t[3].lines_at_most, Some(200));
        assert_eq!(parse(&format(&t)).unwrap(), t);
        assert_eq!(
            format_line(&t[2]),
            "bot-deps: only dependencies; by bot; needs 0 approvals"
        );
        assert!(validate(&t, 1).is_ok());
    }

    #[test]
    fn a_tier_can_need_the_accountable_persons_review() {
        let t = parse("bot-docs: by bot; only docs; needs 0 approvals; needs accountable review")
            .unwrap();
        assert!(t[0].accountable_review);
        assert_eq!(
            format(&t),
            "bot-docs: only docs; by bot; needs 0 approvals; needs accountable review"
        );
    }

    #[test]
    fn a_tier_can_need_owners() {
        let t = parse("security: changes secrets; needs 1 approval; needs owners").unwrap();
        assert!(t[0].owners);
        assert_eq!(
            format(&t),
            "security: changes secrets; needs 1 approval; needs owners"
        );
        let mut s = std_();
        s.owners = true;
        assert!(validate(&[s], 1).is_err());
    }

    #[test]
    fn bad_lines_name_their_number() {
        let e = parse("high: changes x; needs 1 approval\nlow: sometimes; needs 0 approvals")
            .unwrap_err();
        assert_eq!(e.line, Some(2));
        assert!(e.message.contains("isn't a clause"));
        assert_eq!(parse("high: changes x").unwrap_err().line, Some(1));
        assert_eq!(parse("standard: by bot").unwrap_err().line, Some(1));
        assert!(parse("x: needs many approvals").is_err());
        assert_eq!(
            parse("x: changes a; needs no approvals").unwrap()[0].approvals,
            Some(0)
        );
    }

    #[test]
    fn validation_keeps_the_list_honest() {
        // Fewer approvals above than below.
        let mut t = vec![tier("high", 1), tier("higher", 2)];
        t[0].by = vec!["bot".into()];
        t[1].by = vec!["bot".into()];
        assert!(
            validate(&t, 0)
                .unwrap_err()
                .message
                .contains("fewer approvals than higher")
        );
        // A raising tier below the protection's own count; left out,
        // standard goes above it instead.
        let mut t = vec![tier("high", 1), std_()];
        t[0].by = vec!["bot".into()];
        assert!(validate(&t, 2).is_err());
        assert!(validate(&t, 1).is_ok());
        assert!(validate(&t[..1], 2).is_ok());
        // Reported statuses only above standard.
        let mut low = tier("low", 0);
        low.reported = vec!["risk".into()];
        assert!(
            validate(&[std_(), low.clone()], 1)
                .unwrap_err()
                .message
                .contains("never lower")
        );
        assert!(validate(&[low], 0).is_ok());
        // A condition is needed; names are checked.
        assert!(validate(&[tier("x", 1)], 1).is_err());
        let mut bad = tier("Bad", 1);
        bad.by = vec!["bot".into()];
        assert!(validate(&[bad], 1).is_err());
        let mut kind = tier("k", 1);
        kind.by = vec!["robot".into()];
        assert!(validate(&[kind], 1).is_err());
        let mut twice = tier("a", 1);
        twice.by = vec!["bot".into()];
        assert!(validate(&[twice.clone(), twice], 1).is_err());
    }

    fn signals(facts: &[&str], paths: &[&[&str]], by: &[&str], lines: u64) -> Signals {
        Signals {
            facts: set(facts),
            paths: paths.iter().map(|p| set(p)).collect(),
            by: set(by),
            lines,
            failing: BTreeSet::new(),
        }
    }

    #[test]
    fn selection_follows_the_list() {
        let t = example();
        let pick = |s: &Signals, allow| select(&t, 1, s, allow).unwrap();
        // Code by a person: standard.
        let code = signals(&[], &[&[]], &["person"], 10);
        assert_eq!(pick(&code, true).name, "standard");
        // Any condition raises.
        let mig = signals(&[], &[&["migration"]], &["person"], 10);
        let s = pick(&mig, true);
        assert_eq!((s.name.as_str(), s.rank), ("high", 0));
        assert_eq!(describe(&s.reasons[0]), "changes migration");
        let mut risky = code.clone();
        risky.failing = set(&["risk"]);
        assert_eq!(pick(&risky, true).name, "high");
        // All conditions lower: docs needs both only-docs and the size.
        let docs = signals(&[], &[&["docs"], &["docs"]], &["person"], 30);
        assert_eq!(pick(&docs, true).name, "docs");
        let big = signals(&[], &[&["docs"]], &["person"], 300);
        assert_eq!(pick(&big, true).name, "standard");
        let mixed = signals(&[], &[&["docs"], &[]], &["person"], 30);
        assert_eq!(pick(&mixed, true).name, "standard");
        // A tier without people needs the setting and no sensitive facts.
        let s = pick(&docs, false);
        assert_eq!(s.name, "standard");
        assert_eq!(s.passed_over, Some(("docs".into(), "not_allowed".into())));
        let hidden = signals(&["hidden_characters"], &[&["docs"]], &["person"], 3);
        let s = pick(&hidden, true);
        assert_eq!(s.name, "standard");
        assert_eq!(s.passed_over.unwrap().1, "hidden_characters");
        // No tiers: no selection.
        assert!(select(&[], 1, &code, true).is_none());
    }

    #[test]
    fn standard_goes_where_its_approvals_fit_when_left_out() {
        let mut docs = tier("docs", 0);
        docs.only = vec!["docs".into()];
        let mut high = tier("high", 2);
        high.by = vec!["bot".into()];
        let names = |l: Vec<Tier>| l.into_iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(names(ordered(&[docs.clone()], 1)), ["standard", "docs"]);
        assert_eq!(names(ordered(&[high.clone()], 1)), ["high", "standard"]);
        assert_eq!(
            names(ordered(&[high.clone(), docs.clone()], 1)),
            ["high", "standard", "docs"]
        );
        assert!(validate(&[docs.clone()], 1).is_ok());
        let docs_only = signals(&[], &[&["docs"]], &["person"], 3);
        assert_eq!(select(&[docs], 1, &docs_only, true).unwrap().name, "docs");
    }

    fn arb_tier(i: usize) -> impl Strategy<Value = Tier> {
        let facts = prop::sample::subsequence(FACTS.to_vec(), 0..2);
        let classes = prop::sample::subsequence(vec!["docs", "migration", "ci"], 0..2);
        let kinds = prop::sample::subsequence(AUTHOR_KINDS.to_vec(), 0..2);
        let reported = prop::sample::subsequence(vec!["risk"], 0..=1);
        (
            facts,
            classes.clone(),
            classes,
            kinds,
            reported,
            prop::option::of(0u32..100),
            0u8..4,
        )
            .prop_map(move |(f, c, only, by, rep, over, approvals)| Tier {
                name: format!("t{i}"),
                changes: f.into_iter().chain(c).map(str::to_owned).collect(),
                only: only.into_iter().map(str::to_owned).collect(),
                by: by.into_iter().map(str::to_owned).collect(),
                reported: rep.into_iter().map(str::to_owned).collect(),
                lines_over: over,
                approvals: Some(approvals),
                ..Tier::default()
            })
    }

    fn arb_signals() -> impl Strategy<Value = Signals> {
        let classes = prop::sample::subsequence(vec!["docs", "migration", "ci"], 0..3);
        (
            prop::sample::subsequence(FACTS.to_vec(), 0..3),
            prop::collection::vec(classes, 0..4),
            prop::sample::subsequence(AUTHOR_KINDS.to_vec(), 0..3),
            0u64..200,
            prop::sample::subsequence(vec!["risk"], 0..=1),
        )
            .prop_map(|(f, paths, by, lines, failing)| Signals {
                facts: f.into_iter().map(str::to_owned).collect(),
                paths: paths
                    .into_iter()
                    .map(|p| p.into_iter().map(str::to_owned).collect())
                    .collect(),
                by: by.into_iter().map(str::to_owned).collect(),
                lines,
                failing: failing.into_iter().map(str::to_owned).collect(),
            })
    }

    /// A list that validates: tiers sorted by approvals, standard placed
    /// where its count fits, reported statuses only above it.
    fn arb_list() -> impl Strategy<Value = (Vec<Tier>, u8)> {
        (prop::collection::vec(0usize..1, 0..5), 0u8..3).prop_flat_map(|(n, req)| {
            let tiers: Vec<_> = (0..n.len()).map(arb_tier).collect();
            (tiers, Just(req)).prop_map(|(mut tiers, req)| {
                tiers.retain(Tier::has_condition);
                tiers.sort_by_key(|t| std::cmp::Reverse(t.approvals));
                let at = tiers
                    .iter()
                    .position(|t| t.approvals < Some(req))
                    .unwrap_or(tiers.len());
                for t in &mut tiers[at..] {
                    t.reported.clear();
                }
                tiers.retain(Tier::has_condition);
                let at = tiers
                    .iter()
                    .position(|t| t.approvals < Some(req))
                    .unwrap_or(tiers.len());
                tiers.insert(at, std_());
                (tiers, req)
            })
        })
    }

    /// The specification, written out plainly: the first match in order,
    /// any-of above standard, all-of below, tiers without people only
    /// when allowed and admitted.
    fn reference(tiers: &[Tier], s: &Signals, allow: bool) -> String {
        let mut above = true;
        for t in tiers {
            if t.is_standard() {
                above = false;
                continue;
            }
            let mut results = Vec::new();
            if !t.changes.is_empty() {
                results.push(t.changes.iter().any(|c| {
                    if FACTS.contains(&c.as_str()) {
                        s.facts.contains(c)
                    } else {
                        s.paths.iter().any(|p| p.contains(c))
                    }
                }));
            }
            if !t.only.is_empty() {
                results.push(
                    !s.paths.is_empty()
                        && s.paths.iter().all(|p| t.only.iter().any(|c| p.contains(c))),
                );
            }
            if !t.by.is_empty() {
                results.push(t.by.iter().any(|k| s.by.contains(k)));
            }
            if !t.reported.is_empty() {
                results.push(t.reported.iter().any(|c| s.failing.contains(c)));
            }
            if let Some(n) = t.lines_over {
                results.push(s.lines > u64::from(n));
            }
            let m = if above {
                results.iter().any(|r| *r)
            } else {
                results.iter().all(|r| *r)
            };
            let people_ok = t.approvals != Some(0)
                || (allow
                    && !s.facts.contains("sensitive_paths")
                    && !s.facts.contains("outside_scope")
                    && !s.facts.contains("hidden_characters"));
            if m && people_ok {
                return t.name.clone();
            }
        }
        STANDARD.to_owned()
    }

    proptest! {
        #[test]
        fn selection_matches_the_specification(
            (tiers, req) in arb_list(), s in arb_signals(), allow in any::<bool>()
        ) {
            prop_assert!(validate(&tiers, req).is_ok(), "{:?}", validate(&tiers, req));
            let got = select(&tiers, req, &s, allow).unwrap();
            prop_assert_eq!(&got.name, &reference(&tiers, &s, allow));
            // Left out, standard goes to the same place.
            let implicit: Vec<Tier> = tiers.iter().filter(|t| !t.is_standard()).cloned().collect();
            if !implicit.is_empty() {
                prop_assert_eq!(&ordered(&implicit, req), &tiers);
            }
            let list = ordered(&tiers, req);
            prop_assert_eq!(&list[got.rank].name, &got.name);
            // A reported status only ever raises: without it, the tier is
            // never more demanding.
            let mut quiet = s.clone();
            quiet.failing.clear();
            let without = select(&tiers, req, &quiet, allow).unwrap();
            prop_assert!(got.rank <= without.rank);
            // A tier without people never applies to sensitive facts.
            let needs = |t: &Tier| t.approvals.unwrap_or(req);
            if !s.admits_no_review() || !allow {
                prop_assert!(list[got.rank].is_standard() || needs(&list[got.rank]) > 0);
            }
        }
    }
}
