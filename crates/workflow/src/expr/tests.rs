// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
#![allow(clippy::unwrap_used)]

use super::*;

const SCOPE: Scope<'static> = Scope {
    contexts: &["github", "env"],
    functions: &[Function::Success, Function::Failure, Function::HashFiles],
};

fn error(expr: &str) -> Error {
    parse(expr, SCOPE).unwrap_err()
}

#[test]
fn a_function_needs_its_place() {
    assert!(parse("success() && hashFiles('a.lock')", SCOPE).is_ok());
    let nowhere = parse("success()", Scope::default()).unwrap_err();
    assert_eq!(nowhere.message, "Unrecognized function: 'success'");
    assert_eq!(nowhere.at, Some(0));
    assert_eq!(error("always()").message, "Unrecognized function: 'always'");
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
fn a_literal_has_no_members() {
    assert_eq!(error("'a'.b").message, "Unexpected symbol: '.b'");
}

#[test]
fn an_expression_has_a_longest_length() {
    let long = format!("'{}'", "x".repeat(MAX_LENGTH - 2));
    assert!(parse(&long, SCOPE).is_ok());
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
