// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The functions of expressions.

use super::compare::fold_case;
use super::{Error, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    Case,
    Contains,
    StartsWith,
    EndsWith,
    Format,
    Join,
    ToJson,
    FromJson,
    /// These depend on the job; the [`super::Env`] answers them.
    HashFiles,
    Success,
    Failure,
    Always,
    Cancelled,
}

impl Function {
    pub const ALL: [Self; 13] = [
        Self::Case,
        Self::Contains,
        Self::StartsWith,
        Self::EndsWith,
        Self::Format,
        Self::Join,
        Self::ToJson,
        Self::FromJson,
        Self::HashFiles,
        Self::Success,
        Self::Failure,
        Self::Always,
        Self::Cancelled,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Case => "case",
            Self::Contains => "contains",
            Self::StartsWith => "startsWith",
            Self::EndsWith => "endsWith",
            Self::Format => "format",
            Self::Join => "join",
            Self::ToJson => "toJSON",
            Self::FromJson => "fromJSON",
            Self::HashFiles => "hashFiles",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Always => "always",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|f| f.name().eq_ignore_ascii_case(name))
    }

    /// Whether it needs nothing but its arguments.
    pub fn works_everywhere(self) -> bool {
        !matches!(
            self,
            Self::HashFiles | Self::Success | Self::Failure | Self::Always | Self::Cancelled
        )
    }

    pub(super) fn check_count(self, count: usize) -> Result<(), &'static str> {
        let (min, max) = match self {
            Self::Case => (3, usize::MAX),
            Self::Contains | Self::StartsWith | Self::EndsWith => (2, 2),
            Self::Format | Self::HashFiles => (1, 255),
            Self::Join => (1, 2),
            Self::ToJson | Self::FromJson => (1, 1),
            Self::Success | Self::Failure | Self::Always | Self::Cancelled => (0, 0),
        };
        if count < min {
            return Err("Too few parameters supplied");
        }
        if count > max {
            return Err("Too many parameters supplied");
        }
        if self == Self::Case && count.is_multiple_of(2) {
            return Err("Even number of parameters supplied, requires an odd number of parameters");
        }
        Ok(())
    }
}

/// Calls a function that needs only its arguments, whose number is checked.
/// Text it makes stays within `room`.
pub(super) fn call(function: Function, arguments: &[Value], room: usize) -> Result<Value, Error> {
    match (function, arguments) {
        (Function::Case, _) => case(arguments),
        (Function::Contains, [within, item]) => Ok(contains(within, item).into()),
        (Function::StartsWith, [text, part]) => {
            Ok(on_folded(text, part, |text, part| text.starts_with(part)).into())
        }
        (Function::EndsWith, [text, part]) => {
            Ok(on_folded(text, part, |text, part| text.ends_with(part)).into())
        }
        (Function::Format, [format, values @ ..]) => {
            self::format(&format.to_text(), values, room).map(Value::from)
        }
        (Function::Join, [items, separator @ ..]) => join(items, separator.first(), room),
        (Function::ToJson, [value]) => Ok(value.known()?.to_json().into()),
        (Function::FromJson, [text]) => from_json(&text.to_text()),
        _ => Err(Error::evaluation(format!(
            "{} isn’t available here",
            function.name()
        ))),
    }
}

fn case(arguments: &[Value]) -> Result<Value, Error> {
    let (pairs, default) = arguments.as_chunks::<2>();
    for pair in pairs {
        match pair {
            [Value::Bool(true), value] => return Ok(value.clone()),
            [Value::Bool(false), _] => {}
            _ => {
                return Err(Error::evaluation(
                    "case predicate must evaluate to a boolean value",
                ));
            }
        }
    }
    Ok(default.first().cloned().unwrap_or(Value::Null))
}

fn contains(within: &Value, item: &Value) -> bool {
    match within {
        Value::Array(items) => items.iter().any(|i| i.loosely_equals(item)),
        _ => on_folded(within, item, |text, part| text.contains(part)),
    }
}

/// Compares two texts in any case; arrays and objects never match.
fn on_folded(text: &Value, part: &Value, matches: impl Fn(&str, &str) -> bool) -> bool {
    text.is_primitive()
        && part.is_primitive()
        && matches(&fold_case(&text.to_text()), &fold_case(&part.to_text()))
}

pub(super) fn too_large() -> Error {
    Error::evaluation("The maximum allowed memory size was exceeded")
}

/// How much of [`super::MAX_MEMORY`] a text takes.
pub(super) fn size(text: &str) -> usize {
    2 * text.encode_utf16().count()
}

/// A text that grows only as far as there's room.
struct Builder {
    text: String,
    room: usize,
}

impl Builder {
    fn new(room: usize) -> Self {
        Self {
            text: String::new(),
            room,
        }
    }

    fn push(&mut self, text: &str) -> Result<(), Error> {
        self.room = self.room.checked_sub(size(text)).ok_or_else(too_large)?;
        self.text.push_str(text);
        Ok(())
    }
}

/// Replaces `{0}` and the like; `{{` and `}}` stand for one brace.
fn format(format: &str, values: &[Value], room: usize) -> Result<String, Error> {
    let invalid = || Error::evaluation(format!("The following format string is invalid: {format}"));
    let mut out = Builder::new(room);
    let mut rest = format;
    while let Some(brace) = rest.find(['{', '}']) {
        out.push(&rest[..brace])?;
        let after = &rest[brace + 1..];
        let kind = &rest[brace..=brace];
        if let Some(escaped) = after.strip_prefix(kind) {
            out.push(kind)?;
            rest = escaped;
            continue;
        }
        let end = after
            .find('}')
            .filter(|_| kind == "{")
            .ok_or_else(invalid)?;
        let number = &after[..end];
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let value = number.parse().ok().and_then(|n: usize| values.get(n));
        let value = value.ok_or_else(|| {
            Error::evaluation(format!(
                "The following format string references more arguments than were supplied: {format}"
            ))
        })?;
        out.push(&value.to_text())?;
        rest = &after[end + 1..];
    }
    out.push(rest)?;
    Ok(out.text)
}

fn join(items: &Value, separator: Option<&Value>, room: usize) -> Result<Value, Error> {
    let items = match items {
        Value::Array(items) => items,
        Value::Object(_) => return Ok("".into()),
        text => return Ok(text.to_text().as_ref().into()),
    };
    let separator = match separator {
        Some(separator) if separator.is_primitive() => separator.to_text(),
        _ => ",".into(),
    };
    let mut out = Builder::new(room);
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(&separator)?;
        }
        out.push(&item.to_text())?;
    }
    Ok(out.text.into())
}

fn from_json(text: &str) -> Result<Value, Error> {
    if text.trim().is_empty() {
        return Err(Error::evaluation("fromJSON: the text is empty"));
    }
    // The message leaves out the text, which may hold a secret.
    let value = serde_json::from_str(text).map_err(|e| {
        Error::evaluation(format!(
            "fromJSON: not valid JSON at line {}, column {}",
            e.line(),
            e.column()
        ))
    })?;
    // Like in the file itself: no variable or argument can hold it.
    if has_null_character(&value) {
        let message = "fromJSON: a text can’t contain the null character (`\\u0000`)";
        return Err(Error::evaluation(message));
    }
    Ok(value)
}

fn has_null_character(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(has_null_character),
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| key.contains('\0') || has_null_character(value)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}
