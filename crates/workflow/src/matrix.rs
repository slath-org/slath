// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The jobs that a `matrix` makes of one.

use crate::expr::{Env, Error, Object, Value};
use crate::job::MAX_JOBS;
use crate::strategy::Strategy;

/// The most combinations before `exclude` takes some away.
const MAX_PRODUCT: usize = 1024;
/// The most combinations times the size of the matrix, since each of them
/// is compared with all of `include` and `exclude` and may copy it. A
/// matrix can come from the output of a job, so its size says nothing.
const MAX_WORK: usize = 16 * 1024 * 1024;
/// The longest list of values in the name of a job, in characters.
const MAX_LABEL: usize = 100;

fn problem(message: impl Into<String>) -> Error {
    Error {
        message: message.into(),
        at: None,
    }
}

impl Strategy {
    /// The `matrix` of each job, in order; none if the job runs just once.
    pub fn combinations(&self, env: &impl Env) -> Result<Option<Vec<Object>>, Error> {
        let Some(matrix) = &self.matrix else {
            return Ok(None);
        };
        let Value::Object(matrix) = matrix.evaluate(env)? else {
            return Err(problem("`matrix` must be a mapping of lists"));
        };
        let (mut lists, mut include, mut exclude) = (Vec::new(), Vec::new(), Vec::new());
        for (name, value) in matrix.iter() {
            let Value::Array(items) = value else {
                return Err(problem(format!("`matrix.{name}` must be a list")));
            };
            match name {
                "include" => include = rows(name, items)?,
                "exclude" => exclude = rows(name, items)?,
                _ if items.is_empty() => {
                    return Err(problem(format!("`matrix.{name}` has no values")));
                }
                _ => lists.push((name, items.as_slice())),
            }
        }
        let is_list = |name: &str| {
            let is_rows = ["include", "exclude"].contains(&name);
            !is_rows && matrix.get(name).is_some()
        };
        let mut names = exclude.iter().flat_map(|row| row.iter());
        if let Some((name, _)) = names.find(|(name, _)| !is_list(name)) {
            let message = format!("`exclude` names `{name}`, which `matrix` doesn't have");
            return Err(problem(message));
        }

        let count = count_combinations(&lists)?;
        if count.saturating_mul(size(&Value::Object(matrix.clone()))) > MAX_WORK {
            let message = format!("`matrix` is too large for {count} combinations");
            return Err(problem(message));
        }
        let mut found = Vec::new();
        for number in 0..count {
            let values = combination(&lists, count, number);
            let is_excluded = |row: &&Object| {
                let mut row = row.iter();
                row.all(|(name, part)| values.get(name).is_some_and(|v| contains(v, part)))
            };
            if !exclude.iter().any(is_excluded) {
                // The values of the lists, and what `include` adds.
                found.push((values, Object::default()));
            }
        }
        let from_lists = found.len();
        for row in include {
            let mut is_used = false;
            for (values, added) in &mut found[..from_lists] {
                let fits = |(name, value)| values.get(name).is_none_or(|v| equals(v, value));
                if !row.iter().all(fits) {
                    continue;
                }
                is_used = true;
                for (name, value) in row.iter() {
                    if values.get(name).is_none() {
                        added.set(name, value.clone());
                    }
                }
            }
            if !is_used {
                found.push((row.clone(), Object::default()));
            }
            if found.len() > MAX_JOBS {
                break;
            }
        }
        match found.len() {
            0 => Err(problem("`matrix` has no combinations left")),
            1..=MAX_JOBS => {
                let join = |(mut values, added): (Object, Object)| {
                    for (name, value) in added.iter() {
                        values.insert(name, value.clone());
                    }
                    values
                };
                Ok(Some(found.into_iter().map(join).collect()))
            }
            _ => Err(problem(format!(
                "`matrix` makes more than {MAX_JOBS} jobs, the most a run may have"
            ))),
        }
    }
}

/// The entries of `include` or `exclude`.
fn rows<'m>(name: &str, items: &'m [Value]) -> Result<Vec<&'m Object>, Error> {
    let row = |item: &'m Value| match item {
        Value::Object(row) => Ok(&**row),
        _ => Err(problem(format!("`{name}` must be a list of mappings"))),
    };
    items.iter().map(row).collect()
}

/// How many combinations the lists have; none without lists.
fn count_combinations(lists: &[(&str, &[Value])]) -> Result<usize, Error> {
    let first = usize::from(!lists.is_empty());
    let count = lists.iter().try_fold(first, |count, (_, items)| {
        let count = count.checked_mul(items.len());
        count.filter(|count| *count <= MAX_PRODUCT)
    });
    count.ok_or_else(|| {
        problem(format!(
            "`matrix` has more than {MAX_PRODUCT} combinations before `exclude`"
        ))
    })
}

/// One of `count` combinations; the last list changes fastest.
fn combination(lists: &[(&str, &[Value])], count: usize, number: usize) -> Object {
    let mut every = count;
    let values = lists.iter().map(|(name, items)| {
        every /= items.len();
        (*name, items[number / every % items.len()].clone())
    });
    values.collect()
}

/// About how much there is to compare or copy: more than the length of
/// the texts, since each value costs something.
fn size(value: &Value) -> usize {
    16 + match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(size).sum(),
        Value::Object(object) => object.iter().map(|(k, v)| k.len() + size(v)).sum(),
        _ => 0,
    }
}

/// Whether both are the same, text in any case as everywhere in
/// expressions.
fn equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| equals(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            let mut entries = a.iter();
            a.iter().count() == b.iter().count()
                && entries.all(|(name, a)| b.get(name).is_some_and(|b| equals(a, b)))
        }
        _ => a.loosely_equals(b),
    }
}

/// Whether `value` has everything `part` names, as `exclude` compares.
fn contains(value: &Value, part: &Value) -> bool {
    match (value, part) {
        (Value::Object(value), Value::Object(part)) => {
            let mut part = part.iter();
            part.all(|(name, part)| value.get(name).is_some_and(|v| contains(v, part)))
        }
        _ => equals(value, part),
    }
}

/// The values of a combination for the name of its job, such as
/// `linux, 3.12`.
pub fn label(combination: &Object) -> String {
    fn add(texts: &mut Vec<String>, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| add(texts, item)),
            Value::Object(object) => object.iter().for_each(|(_, value)| add(texts, value)),
            _ => {
                let text = value.to_text();
                let is_empty = text.trim().is_empty();
                texts.extend((!is_empty).then(|| text.to_string()));
            }
        }
    }
    let mut texts = Vec::new();
    combination
        .iter()
        .for_each(|(_, value)| add(&mut texts, value));
    let text = texts.join(", ");
    match text.char_indices().nth(MAX_LABEL) {
        Some(_) => text.chars().take(MAX_LABEL - 1).chain(['…']).collect(),
        None => text,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::expr::Function;
    use crate::strategy::Data;

    struct Nothing;

    impl Env for Nothing {
        fn context(&self, _: &str) -> Value {
            Value::Null
        }
        fn call(&self, _: Function, _: &[Value]) -> Result<Value, String> {
            Ok(Value::Null)
        }
    }

    fn combinations(matrix: &str) -> Result<Vec<String>, String> {
        let strategy = Strategy {
            matrix: Some(Data::Value(serde_json::from_str(matrix).unwrap())),
            ..Strategy::default()
        };
        let found = strategy.combinations(&Nothing);
        let found = found.map_err(|e| e.message)?.unwrap();
        Ok(found
            .into_iter()
            .map(|object| serde_json::to_string(&Value::from(object)).unwrap())
            .collect())
    }

    #[test]
    fn conf_ci_01_matrix_combines_all_values_in_order() {
        let found = combinations(r#"{"os": ["a", "b"], "v": [1, 2.5], "x": [null]}"#).unwrap();
        assert_eq!(
            found,
            [
                r#"{"os":"a","v":1,"x":null}"#,
                r#"{"os":"a","v":2.5,"x":null}"#,
                r#"{"os":"b","v":1,"x":null}"#,
                r#"{"os":"b","v":2.5,"x":null}"#,
            ]
        );
        assert!(
            Strategy::default()
                .combinations(&Nothing)
                .unwrap()
                .is_none()
        );
    }

    /// The example in GitHub's documentation.
    #[test]
    fn conf_ci_01_matrix_include_adds_values_or_combinations() {
        let found = combinations(
            r#"{"fruit": ["apple", "pear"], "animal": ["cat", "dog"], "include": [
                {"color": "green"},
                {"color": "pink", "animal": "cat"},
                {"fruit": "apple", "shape": "circle"},
                {"fruit": "banana"},
                {"fruit": "banana", "animal": "cat"}
            ]}"#,
        );
        assert_eq!(
            found.unwrap(),
            [
                r#"{"fruit":"apple","animal":"cat","color":"pink","shape":"circle"}"#,
                r#"{"fruit":"apple","animal":"dog","color":"green","shape":"circle"}"#,
                r#"{"fruit":"pear","animal":"cat","color":"pink"}"#,
                r#"{"fruit":"pear","animal":"dog","color":"green"}"#,
                r#"{"fruit":"banana"}"#,
                r#"{"fruit":"banana","animal":"cat"}"#,
            ]
        );
        let only = combinations(r#"{"include": [{"a": 1}, {"a": 1, "b": 2}]}"#).unwrap();
        assert_eq!(only, [r#"{"a":1}"#, r#"{"a":1,"b":2}"#]);
    }

    #[test]
    fn conf_ci_01_matrix_exclude_removes_what_it_names() {
        let found = combinations(
            r#"{"os": [{"name": "Linux", "v": 1}, {"name": "mac", "v": 2}], "n": [1, 2],
                "exclude": [{"os": {"name": "linux"}, "n": 2}, {"os": {"v": 2}, "n": 1}]}"#,
        );
        assert_eq!(
            found.unwrap(),
            [
                r#"{"os":{"name":"Linux","v":1},"n":1}"#,
                r#"{"os":{"name":"mac","v":2},"n":2}"#,
            ]
        );
    }

    #[test]
    fn a_matrix_that_makes_no_sense_is_an_error() {
        let long = |n: usize| format!("[{}]", vec!["1"; n].join(","));
        for (matrix, message) in [
            ("[1]".to_owned(), "must be a mapping"),
            (r#"{"a": 1}"#.into(), "`matrix.a` must be a list"),
            (r#"{"a": []}"#.into(), "`matrix.a` has no values"),
            (
                r#"{"a": [1], "include": [1]}"#.into(),
                "`include` must be a list",
            ),
            (r#"{"a": [1], "exclude": [{"b": 1}]}"#.into(), "names `b`"),
            (
                r#"{"a": [1], "exclude": [{"a": 1}]}"#.into(),
                "no combinations left",
            ),
            (r#"{"include": []}"#.into(), "no combinations left"),
            (format!(r#"{{"a": {}}}"#, long(257)), "more than 256 jobs"),
            (
                format!(r#"{{"a": {0}, "b": {0}}}"#, long(33)),
                "more than 1024 combinations",
            ),
        ] {
            let error = combinations(&matrix).unwrap_err();
            assert!(error.contains(message), "{matrix}: {error}");
        }
    }

    #[test]
    fn a_huge_matrix_is_refused_before_it_costs_anything() {
        let names = |n: usize| {
            let names: Vec<_> = (0..n).map(|i| format!(r#""n{i}": 1"#)).collect();
            names.join(",")
        };
        let list = vec!["1"; 256].join(",");
        let matrix = format!(r#"{{"a": [{list}], "include": [{{{}}}]}}"#, names(50_000));
        let error = combinations(&matrix).unwrap_err();
        assert!(error.contains("too large for 256"), "{error}");
        // The same is fine for a single job.
        let matrix = format!(r#"{{"a": [1], "include": [{{{}}}]}}"#, names(5_000));
        assert_eq!(combinations(&matrix).unwrap().len(), 1);
    }

    #[test]
    fn a_label_lists_the_values() {
        let label = |json| match serde_json::from_str(json).unwrap() {
            Value::Object(object) => label(&object),
            _ => String::new(),
        };
        let json = r#"{"os": {"name": "a", "v": [1, 2.5]}, "x": null, "y": true}"#;
        assert_eq!(label(json), "a, 1, 2.5, true");
        let long = label(&format!(r#"{{"a": "{}"}}"#, "ü".repeat(101)));
        assert_eq!(long.chars().count(), 100);
        assert!(long.ends_with("ü…"));
    }
}
