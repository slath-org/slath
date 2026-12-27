// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The values of expressions, and how they convert and compare.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};

use super::Error;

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
    /// Set if more belongs to it that isn't known yet.
    unknown: Option<Arc<Unknown>>,
}

/// What isn't known of an object.
#[derive(Debug)]
struct Unknown {
    /// What expressions call the object.
    of: String,
    /// The keys in lower case. None if it's everything that isn't there.
    keys: Option<BTreeSet<String>>,
}

impl Object {
    /// Says that more belongs to it than is known. An expression that asks
    /// for the rest is an error then, instead of `null`. `name` is what
    /// expressions call the object.
    #[must_use]
    pub fn partly_known(mut self, name: &str) -> Self {
        self.unknown = Some(Arc::new(Unknown {
            of: name.to_owned(),
            keys: None,
        }));
        self
    }

    /// What's the same in both objects. The rest isn't known, in objects
    /// within them too; what neither has is `null`, as always.
    #[must_use]
    pub fn in_common(&self, other: &Self, name: &str) -> Self {
        let mut common = Self::default();
        let mut keys = BTreeSet::new();
        for (key, value) in self.iter() {
            match (value, other.get(key)) {
                (Value::Object(one), Some(Value::Object(two))) => {
                    let within = one.in_common(two, &format!("{name}.{key}"));
                    common.insert(key, within.into());
                }
                (_, Some(two)) if value.to_json() == two.to_json() => {
                    common.insert(key, value.clone());
                }
                _ => {
                    keys.insert(key.to_lowercase());
                }
            }
        }
        let is_new = |(key, _): &(&str, &Value)| self.get(key).is_none();
        let new = other.iter().filter(is_new);
        keys.extend(new.map(|(key, _)| key.to_lowercase()));
        if !keys.is_empty() {
            common.unknown = Some(Arc::new(Unknown {
                of: name.to_owned(),
                keys: Some(keys),
            }));
        }
        common
    }

    /// Whether the object has this key, or may have it once all is known.
    fn is_unknown(&self, key: &str) -> Option<&str> {
        let unknown = self.unknown.as_deref()?;
        let keys = unknown.keys.as_ref();
        let is_unknown = keys.is_none_or(|keys| keys.contains(&key.to_lowercase()));
        is_unknown.then_some(&unknown.of)
    }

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

    /// Adds an entry, or changes the value of the one with this key.
    pub fn set(&mut self, key: &str, value: Value) {
        let known = self.by_key.get(&key.to_lowercase());
        match known.and_then(|index| self.entries.get_mut(*index)) {
            Some((_, known)) => *known = value,
            None => self.insert(key, value),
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
    /// The member with this key. What isn't there but may come is an error.
    pub(super) fn member(&self, key: &Value) -> Result<Option<Value>, Error> {
        match self {
            Self::Object(object) if key.is_primitive() => {
                let key = key.to_text();
                match (object.get(&key), object.is_unknown(&key)) {
                    (None, Some(name)) => Err(Error::unknown(format!("{name}.{key}"))),
                    (found, _) => Ok(found.cloned()),
                }
            }
            Self::Array(items) => {
                let index = key.to_number();
                // Fractions are cut; the cast is exact for any index in range.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let index = (index >= 0.0 && index.is_finite()).then_some(index as usize);
                Ok(index.and_then(|index| items.get(index)).cloned())
            }
            _ => Ok(None),
        }
    }

    /// Fails if a part of it isn't known yet, at any depth.
    pub(super) fn known(&self) -> Result<&Self, Error> {
        match self {
            Self::Object(object) => {
                if let Some(unknown) = &object.unknown {
                    return Err(Error::unknown(unknown.of.clone()));
                }
                for (_, value) in object.iter() {
                    value.known()?;
                }
            }
            Self::Array(items) => {
                for value in items.iter() {
                    value.known()?;
                }
            }
            _ => {}
        }
        Ok(self)
    }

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

/// Writes JSON, whole numbers without a decimal point.
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            // Below 2^53 every whole number has a double of its own.
            #[allow(clippy::cast_possible_truncation)]
            Self::Number(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => {
                serializer.serialize_i64(*n as i64)
            }
            Self::Number(n) => serializer.serialize_f64(*n),
            Self::String(text) => serializer.serialize_str(text),
            Self::Array(items) => serializer.collect_seq(items.iter()),
            Self::Object(object) => serializer.collect_map(object.iter()),
        }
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
        assert_eq!(serde_json::to_string(&value).unwrap(), r#"{"b":1,"a":[]}"#);
    }

    #[test]
    fn a_written_value_reads_back_the_same() {
        for json in [
            r#"[null,true,-3,0.1,1e+21,"\u001b ü",{"a":{}}]"#,
            "9007199254740991",
            "9.007199254740992e+15",
        ] {
            let value: Value = serde_json::from_str(json).unwrap();
            let written = serde_json::to_string(&value).unwrap();
            let again: Value = serde_json::from_str(&written).unwrap();
            assert_eq!(value.to_json(), again.to_json(), "{written}");
        }
        assert_eq!(
            serde_json::to_string(&Value::Number(f64::NAN)).unwrap(),
            "null"
        );
        assert_eq!(serde_json::to_string(&Value::Number(-0.0)).unwrap(), "0");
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
