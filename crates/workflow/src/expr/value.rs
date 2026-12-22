// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The values of expressions, and how they convert and compare.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// A value. Cloning is cheap: text, arrays, and objects are shared.
#[derive(Debug, Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(Arc<str>),
    Array(Arc<Vec<Value>>),
    Object(Arc<Object>),
}

/// An object keeps the order of its keys and finds them in any case.
#[derive(Debug, Clone, Default)]
pub struct Object {
    entries: Vec<(String, Value)>,
    by_key: HashMap<String, usize>,
}

impl Object {
    /// Adds an entry. Of keys that differ only in case, the first stays.
    pub fn insert(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        if let std::collections::hash_map::Entry::Vacant(free) =
            self.by_key.entry(key.to_lowercase())
        {
            free.insert(self.entries.len());
            self.entries.push((key, value));
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        let index = self.by_key.get(&key.to_lowercase())?;
        self.entries.get(*index).map(|(_, value)| value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl<K: Into<String>> FromIterator<(K, Value)> for Object {
    fn from_iter<I: IntoIterator<Item = (K, Value)>>(entries: I) -> Self {
        let mut object = Self::default();
        for (key, value) in entries {
            object.insert(key, value);
        }
        object
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::String(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::String(text.into())
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<Object> for Value {
    fn from(object: Object) -> Self {
        Self::Object(Arc::new(object))
    }
}

impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Self {
        Self::Array(Arc::new(items))
    }
}

impl Value {
    /// The name of its type, as messages use it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Null => "Null",
            Self::Bool(_) => "Boolean",
            Self::Number(_) => "Number",
            Self::String(_) => "String",
            Self::Array(_) => "Array",
            Self::Object(_) => "Object",
        }
    }

    /// The value as text, as it's inserted into a string.
    pub fn to_text(&self) -> Arc<str> {
        match self {
            Self::Null => "".into(),
            Self::Bool(true) => "true".into(),
            Self::Bool(false) => "false".into(),
            Self::Number(n) => number_to_text(*n).into(),
            Self::String(s) => s.clone(),
            Self::Array(_) | Self::Object(_) => self.kind().into(),
        }
    }

    /// The value as indented JSON.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, 0);
        out
    }

    fn write_json(&self, out: &mut String, depth: usize) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(_) => out.push_str(&self.to_text()),
            Self::Number(n) if n.is_finite() => out.push_str(&number_to_text(*n)),
            Self::Number(_) => out.push_str("null"),
            Self::String(s) => write_json_string(out, s),
            Self::Array(items) => {
                write_json_list(out, depth, ['[', ']'], items.iter(), |out, item| {
                    item.write_json(out, depth + 1);
                });
            }
            Self::Object(object) => {
                write_json_list(
                    out,
                    depth,
                    ['{', '}'],
                    object.iter(),
                    |out, (key, value)| {
                        write_json_string(out, key);
                        out.push_str(": ");
                        value.write_json(out, depth + 1);
                    },
                );
            }
        }
    }
}

fn write_json_list<T>(
    out: &mut String,
    depth: usize,
    [open, close]: [char; 2],
    items: impl Iterator<Item = T>,
    write: impl Fn(&mut String, T),
) {
    out.push(open);
    let mut empty = true;
    for item in items {
        out.push_str(if empty { "\n" } else { ",\n" });
        out.push_str(&"  ".repeat(depth + 1));
        write(out, item);
        empty = false;
    }
    if !empty {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    }
    out.push(close);
}

fn write_json_string(out: &mut String, text: &str) {
    out.push_str(&serde_json::Value::from(text).to_string());
}

/// A number as JavaScript writes it, with at most 15 decimal places.
fn number_to_text(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    // Rust writes the shortest digits that read back as the same number,
    // as JavaScript does, but never an exponent.
    let rounded = if n.abs() < 1e21 {
        format!("{n:.15}").parse().unwrap_or(n)
    } else {
        n
    };
    if rounded == 0.0 {
        return "0".into();
    }
    if (1e-6..1e21).contains(&rounded.abs()) {
        return format!("{rounded}");
    }
    let text = format!("{rounded:e}");
    if text.contains("e-") {
        text
    } else {
        text.replace('e', "e+")
    }
}

/// Reads JSON, keeping the order of keys.
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Value;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
                Ok(value.into())
            }
            #[allow(clippy::cast_precision_loss)] // every number is a double
            fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
                Ok(Value::Number(value as f64))
            }
            #[allow(clippy::cast_precision_loss)]
            fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
                Ok(Value::Number(value as f64))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_str<E>(self, value: &str) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(items.into())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
                let mut object = Object::default();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    object.insert(key, value);
                }
                Ok(object.into())
            }
        }
        deserializer.deserialize_any(Json)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn json_keeps_the_order_of_keys_and_the_first_of_a_name() {
        let value: Value = serde_json::from_str(r#"{"b": 1, "a": [], "B": 2}"#).unwrap();
        assert_eq!(value.to_json(), "{\n  \"b\": 1,\n  \"a\": []\n}");
    }

    #[test]
    fn numbers_are_written_as_javascript_does() {
        for (number, written) in [
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (0.000_001, "0.000001"),
            (0.000_000_1, "1e-7"),
            (-0.0, "0"),
            (0.1, "0.1"),
            (-1.5, "-1.5"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(Value::Number(number).to_text().as_ref(), written);
        }
    }

    #[test]
    fn types_are_compared_as_numbers() {
        assert!(Value::Null.loosely_equals(&"".into()));
        assert!(Value::from(true).loosely_equals(&"0x1".into()));
        assert!(!Value::from("inf").loosely_equals(&f64::INFINITY.into()));
        assert!(!Value::from("ı").loosely_equals(&"I".into()));
        let list = Value::from(vec![Value::Null]);
        assert!(list.loosely_equals(&list.clone()));
        assert!(!list.loosely_equals(&vec![Value::Null].into()));
    }
}
