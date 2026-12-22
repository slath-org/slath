// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Runs GitHub's own expression tests (`tests/expressions/`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use slath_workflow::expr::{Env, Error, Function, Object, Scope, Value, parse};

/// Messages Slath words differently on purpose, by GitHub's text: these
/// say which function failed, and never repeat its input.
const REWORDED: [(&str, &str); 2] = [
    ("empty input", "fromJSON: the text is empty"),
    (
        "Error parsing JSON when evaluating fromJson",
        "fromJSON: not valid JSON",
    ),
];

#[derive(Deserialize)]
struct Case {
    expr: String,
    #[serde(default)]
    contexts: Option<Value>,
    result: Option<Expected>,
    err: Option<Failure>,
}

#[derive(Deserialize)]
struct Expected {
    kind: String,
    value: Value,
}

#[derive(Deserialize)]
struct Failure {
    kind: String,
    value: String,
}

struct Contexts(Object);

impl Env for Contexts {
    fn context(&self, name: &str) -> Value {
        self.0.get(name).cloned().unwrap_or(Value::Null)
    }

    fn call(&self, function: Function, _: &[Value]) -> Result<Value, String> {
        Err(format!("{} isn't tested here", function.name()))
    }
}

/// An error with its place, as GitHub words it.
fn full_message(error: &Error, expr: &str) -> String {
    match error.at {
        Some(at) => format!(
            "{error}. Located at position {} within expression: {expr}",
            at + 1
        ),
        None => format!("{error}. Located within expression: {expr}"),
    }
}

fn check(case: &Case) -> Result<(), String> {
    let contexts = match &case.contexts {
        Some(Value::Object(object)) => object.as_ref().clone(),
        _ => Object::default(),
    };
    let names: Vec<&str> = contexts.iter().map(|(name, _)| name).collect();
    let scope = Scope {
        contexts: &names,
        functions: &[],
    };
    let parsed = parse(&case.expr, scope).map_err(|e| ("parsing", e));
    let result = parsed.and_then(|expr| {
        expr.evaluate(&Contexts(contexts.clone()))
            .map_err(|e| ("evaluation", e))
    });
    match (result, &case.result, &case.err) {
        (Ok(value), Some(expected), None) => {
            let same = value.kind() == expected.kind && value.to_json() == expected.value.to_json();
            if same {
                return Ok(());
            }
            Err(format!("got {} {}", value.kind(), value.to_json()))
        }
        (Err((stage, error)), None, Some(expected)) => {
            // Slath reads tokens and structure in one step.
            let stage_fits = stage == expected.kind || expected.kind == "lexing";
            let wanted = REWORDED
                .iter()
                .find(|(github, _)| *github == expected.value)
                .map_or(expected.value.as_str(), |(_, slath)| slath);
            let message = full_message(&error, &case.expr);
            if stage_fits && message.contains(wanted) {
                return Ok(());
            }
            Err(format!("got a {stage} error: {message}"))
        }
        (Ok(value), _, _) => Err(format!("got {}, not an error", value.to_json())),
        (Err((_, error)), _, _) => Err(format!("got an error: {error}")),
    }
}

#[test]
fn conf_ci_10_expr_githubs_cases_pass() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expressions");
    let mut count = 0;
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let groups: BTreeMap<String, Vec<Case>> = serde_json::from_str(&text).unwrap();
        for (group, cases) in groups {
            for case in cases {
                count += 1;
                if let Err(problem) = check(&case) {
                    let expr: String = case.expr.chars().take(100).collect();
                    let file = path.file_name().unwrap().to_string_lossy();
                    failures.push(format!("{file} {group}: {expr}\n    {problem}"));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {count} fail:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(count, 1020, "the number of cases changed");
}
