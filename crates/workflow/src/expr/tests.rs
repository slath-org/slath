// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! What GitHub's cases (`tests/expressions.rs`) leave out.
#![allow(clippy::unwrap_used)]

use super::*;

struct Job;

impl Env for Job {
    fn context(&self, name: &str) -> Value {
        match name {
            "github" => serde_json::from_str(r#"{"Ref": "main", "n": [1, 2]}"#).unwrap(),
            _ => Value::Null,
        }
    }

    fn call(&self, function: Function, arguments: &[Value]) -> Result<Value, String> {
        match function {
            Function::Success => Ok(true.into()),
            Function::HashFiles => Ok(arguments[0].clone()),
            _ => Err("no such file".into()),
        }
    }
}

const SCOPE: Scope<'static> = Scope {
    contexts: &["github", "env"],
    functions: &[Function::Success, Function::Failure, Function::HashFiles],
};

fn text(expr: &str) -> String {
    let value = parse(expr, SCOPE).unwrap().evaluate(&Job).unwrap();
    value.to_text().to_string()
}

fn error(expr: &str) -> Error {
    match parse(expr, SCOPE) {
        Ok(expr) => expr.evaluate(&Job).unwrap_err(),
        Err(error) => error,
    }
}

#[test]
fn names_work_in_any_case() {
    assert_eq!(text("GitHub.ref"), "main");
    assert_eq!(text("github['REF']"), "main");
    assert_eq!(text("StartsWith(github.ref, 'MA')"), "true");
}

#[test]
fn quotes_are_escaped_by_doubling_every_one() {
    assert_eq!(text("'it''s ''here'''"), "it's 'here'");
}

#[test]
fn a_function_needs_its_place() {
    assert_eq!(text("success() && hashFiles('a.lock')"), "a.lock");
    let nowhere = parse("success()", Scope::default()).unwrap_err();
    assert_eq!(nowhere.message, "Unrecognized function: 'success'");
    assert_eq!(nowhere.at, Some(0));
    assert_eq!(error("always()").message, "Unrecognized function: 'always'");
}

#[test]
fn a_function_of_the_job_may_fail() {
    assert_eq!(error("failure()").message, "no such file");
}

#[test]
fn a_context_without_a_value_is_null() {
    assert_eq!(text("env.anything.at.all || 'none'"), "none");
}

#[test]
fn an_argument_must_follow_a_comma() {
    assert_eq!(error("join(github.n,)").message, "Unexpected symbol: ')'");
}

#[test]
fn positions_count_characters_across_lines() {
    assert_eq!(error("'ä' == 'ä'\n&& nope.x").at, Some(14));
}

#[test]
fn json_errors_never_repeat_the_text() {
    let error = error("fromJSON('{\"token\": s3cret}')");
    assert!(!error.message.contains("s3cret"), "{error}");
    assert!(error.message.contains("line 1"), "{error}");
}

#[test]
fn json_holds_no_null_character() {
    for json in [
        r#""\u0000""#,
        r#"[1, {"a": "b\u0000"}]"#,
        r#"{"\u0000": 1}"#,
    ] {
        let error = error(&format!("fromJSON('{json}')"));
        assert!(error.message.contains("null character"), "{json}: {error}");
    }
    // Only looks like one.
    assert_eq!(text(r#"fromJSON('"\\u0000"')"#), r"\u0000");
}

#[test]
fn only_text_still_in_use_counts() {
    // Each part takes 600 KB and gives them back.
    let big = format!("format('{}', '{}')", "{0}".repeat(1000), "x".repeat(300));
    let once = format!("contains({big}, 'x')");
    assert_eq!(text(&format!("{once} && {once} && {once}")), "true");
    assert!(error(&format!("{big} == {big}")).message.contains("memory"));
}

#[test]
fn a_literal_has_no_members() {
    assert_eq!(error("'a'.b").message, "Unexpected symbol: '.b'");
    assert_eq!(text("('a').b"), "");
}

#[test]
fn an_expression_has_a_longest_length() {
    let long = format!("'{}'", "x".repeat(MAX_LENGTH - 2));
    assert_eq!(text(&long).len(), MAX_LENGTH - 2);
    assert!(error(&format!("{long} ")).message.contains("length"));
}

#[test]
fn walking_visits_every_part() {
    let expr = parse("!github.a[env.b] || contains(env.c, 'x') == true", SCOPE).unwrap();
    let mut contexts = Vec::new();
    expr.walk(&mut |e| {
        if let Expr::Context(name) = e {
            contexts.push(name.as_str());
        }
    });
    assert_eq!(contexts, ["github", "env", "env"]);
}

/// Knows only a part of `github`.
struct Before;

impl Env for Before {
    fn context(&self, name: &str) -> Value {
        let object = |text: &str| match serde_json::from_str(text).unwrap() {
            Value::Object(object) => Object::clone(&object),
            other => panic!("{other:?}"),
        };
        let one =
            object(r#"{"ref": "main", "n": [1], "event": {"id": 1, "kind": "x"}, "sha": "a"}"#);
        let two = object(r#"{"Ref": "main", "n": [2], "event": {"id": 2, "kind": "x"}, "new": 1}"#);
        match name {
            "github" => one.in_common(&two, "github").into(),
            _ => object(r#"{"ONE": "1"}"#).partly_known("env").into(),
        }
    }

    fn call(&self, _: Function, _: &[Value]) -> Result<Value, String> {
        Ok(true.into())
    }
}

#[test]
fn conf_ci_20_what_is_not_known_is_never_guessed() {
    let result = |expr: &str| {
        let value = parse(expr, SCOPE).unwrap().evaluate(&Before);
        match value {
            Ok(value) => value.to_text().to_string(),
            Err(error) => format!("? {}", error.unknown.unwrap()),
        }
    };
    for (expr, expected) in [
        ("github.ref", "main"),
        ("github.REF", "main"),
        ("github.event.kind", "x"),
        // Neither has it, so nothing will.
        ("github.nothing.at.all", ""),
        ("github.event.nothing", ""),
        ("env.one", "1"),
        ("github.SHA", "? github.SHA"),
        ("github.new", "? github.new"),
        ("github.n[0]", "? github.n"),
        ("github.event.id", "? github.event.id"),
        ("env[github.ref]", "? env.main"),
        // Only what an expression gets to counts.
        ("github.ref == 'main' || github.sha == 'a'", "true"),
        ("github.ref != 'main' && github.sha == 'a'", "false"),
        ("github.sha == 'a' || github.ref == 'main'", "? github.sha"),
        // All of it includes what isn't known.
        ("toJSON(github.event)", "? github.event"),
        ("toJSON(github)", "? github"),
        ("contains(env.*, '1')", "? env"),
        ("contains(github.event.*, 'x')", "? github.event"),
    ] {
        assert_eq!(result(expr), expected, "{expr}");
    }
}
