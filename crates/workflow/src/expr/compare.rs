// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! How values convert to numbers and compare.

use std::cmp::Ordering;
use std::sync::Arc;

use super::Value;

impl Value {
    /// Whether `if:` runs on it.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::String(s) => !s.is_empty(),
            Self::Array(_) | Self::Object(_) => true,
        }
    }

    pub(super) fn is_primitive(&self) -> bool {
        !matches!(self, Self::Array(_) | Self::Object(_))
    }

    pub(super) fn to_number(&self) -> f64 {
        match self {
            Self::Null => 0.0,
            Self::Bool(value) => f64::from(u8::from(*value)),
            Self::Number(n) => *n,
            Self::String(s) => text_to_number(s),
            Self::Array(_) | Self::Object(_) => f64::NAN,
        }
    }

    /// `==`: text in any case, and only the same array or object, not an
    /// equal one.
    pub fn loosely_equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Array(a), Self::Array(b)) => Arc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Arc::ptr_eq(a, b),
            _ => self.compare(other) == Some(Ordering::Equal),
        }
    }

    /// The order of two values, if they have one. Values of different types
    /// are compared as numbers.
    pub(super) fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Null, Self::Null) => Some(Ordering::Equal),
            (Self::Bool(a), Self::Bool(b)) => Some(a.cmp(b)),
            (Self::String(a), Self::String(b)) => {
                Some(fold_case(a).encode_utf16().cmp(fold_case(b).encode_utf16()))
            }
            (a, b) if a.is_primitive() && b.is_primitive() => {
                a.to_number().partial_cmp(&b.to_number())
            }
            _ => None,
        }
    }
}

/// Upper case for comparing text. The dotless i stays: its upper case is
/// the I of other languages.
pub(super) fn fold_case(text: &str) -> String {
    text.split_inclusive('ı')
        .map(|part| match part.strip_suffix('ı') {
            Some(rest) => rest.to_uppercase() + "ı",
            None => part.to_uppercase(),
        })
        .collect()
}

/// Text as a number: decimal, `0x`, or `0o`; empty text is 0, and anything
/// else isn't a number.
pub(crate) fn text_to_number(text: &str) -> f64 {
    let text = text.trim();
    let digits = |digits: &str, radix| {
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return f64::NAN;
        }
        digits.chars().fold(0.0, |n, c| {
            n * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or_default())
        })
    };
    if let Some(hex) = text.strip_prefix("0x") {
        return digits(hex, 16);
    }
    if let Some(octal) = text.strip_prefix("0o") {
        return digits(octal, 8);
    }
    match text {
        "" => 0.0,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        // Rust also reads words such as `inf`.
        _ if text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) =>
        {
            text.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}
