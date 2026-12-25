// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Text with `${{ }}` in it.

use std::ops::Range;

use crate::expr::{Env, Error, Expr, Function, Scope, Value, parse};

#[derive(Debug, Clone, Default)]
pub struct Template {
    source: String,
    parts: Vec<Part>,
}

#[derive(Debug, Clone)]
enum Part {
    /// Where it stands in the source.
    Text(Range<usize>),
    Expr(Expr),
}

impl Template {
    /// The place of an error counts characters from the start of the text.
    pub fn parse(text: &str, scope: Scope<'_>) -> Result<Self, Error> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find("${{") {
            if open > 0 {
                let start = text.len() - rest.len();
                parts.push(Part::Text(start..start + open));
            }
            let inside = &rest[open + 3..];
            let at = |tail: &str| text[..text.len() - tail.len()].chars().count();
            let Some(length) = expression_end(inside) else {
                return Err(Error {
                    message: "`${{` has no closing `}}`".into(),
                    at: Some(at(&rest[open..])),
                });
            };
            let expr = &inside[..length];
            if expr.trim().is_empty() {
                return Err(Error {
                    message: "`${{ }}` is empty".into(),
                    at: Some(at(&rest[open..])),
                });
            }
            let expr = parse(expr, scope).map_err(|e| Error {
                at: Some(at(inside) + e.at.unwrap_or_default()),
                ..e
            })?;
            parts.push(Part::Expr(expr));
            rest = &inside[length + 2..];
        }
        if !rest.is_empty() {
            parts.push(Part::Text(text.len() - rest.len()..text.len()));
        }
        Ok(Self {
            source: text.to_owned(),
            parts,
        })
    }

    /// The text as the file has it, for whoever computes it later.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The text, if there's nothing to compute.
    pub fn fixed(&self) -> Option<&str> {
        match &self.parts[..] {
            [] | [Part::Text(_)] => Some(&self.source),
            _ => None,
        }
    }

    /// The expression, if there's nothing around it.
    pub fn single(&self) -> Option<&Expr> {
        match &self.parts[..] {
            [Part::Expr(expr)] => Some(expr),
            _ => None,
        }
    }

    pub fn expressions(&self) -> impl Iterator<Item = &Expr> {
        self.parts.iter().filter_map(|part| match part {
            Part::Expr(expr) => Some(expr),
            Part::Text(_) => None,
        })
    }

    /// The value; an expression with nothing around it keeps its type.
    pub fn evaluate(&self, env: &impl Env) -> Result<Value, Error> {
        if let Some(expr) = self.single() {
            return expr.evaluate(env);
        }
        let mut text = String::new();
        for part in &self.parts {
            match part {
                Part::Text(part) => text.push_str(&self.source[part.clone()]),
                Part::Expr(expr) => text.push_str(&expr.evaluate(env)?.to_text()),
            }
        }
        Ok(text.into())
    }
}

/// Where the `}}` stands that isn't inside quotes.
pub(crate) fn expression_end(text: &str) -> Option<usize> {
    let mut quoted = false;
    text.char_indices().find_map(|(i, c)| {
        quoted ^= c == '\'';
        (!quoted && text[i..].starts_with("}}")).then_some(i)
    })
}

/// The expression of an `if:`.
#[derive(Debug, Clone)]
pub struct Condition {
    /// The text as the file has it, which may be inside `${{ }}`.
    pub source: String,
    pub expr: Expr,
    /// It asks for the outcome itself, with `failure()` or the like.
    /// Otherwise it holds only while everything before has succeeded.
    pub checks_status: bool,
}

impl Condition {
    /// Reads a condition, with or without `${{ }}` around all of it.
    pub fn parse(text: &str, scope: Scope<'_>) -> Result<Self, Error> {
        let expr = if text.contains("${{") {
            let template = Template::parse(text.trim_end(), scope)?;
            // Text around an expression makes the whole a text that isn't
            // empty, and so always true.
            template.single().cloned().ok_or_else(|| Error {
                message: "text around `${{ }}` makes this always true; \
                          write the whole condition without `${{ }}`"
                    .into(),
                at: Some(0),
            })?
        } else {
            parse(text, scope)?
        };
        let mut checks_status = false;
        expr.walk(&mut |e| {
            checks_status |= matches!(
                e,
                Expr::Call(
                    Function::Success | Function::Failure | Function::Always | Function::Cancelled,
                    _
                )
            );
        });
        Ok(Self {
            source: text.to_owned(),
            expr,
            checks_status,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Fixed;

    impl Env for Fixed {
        fn context(&self, _: &str) -> Value {
            2.0.into()
        }
        fn call(&self, _: Function, _: &[Value]) -> Result<Value, String> {
            Ok(true.into())
        }
    }

    const SCOPE: Scope<'static> = Scope {
        contexts: &["n"],
        functions: &[Function::Failure],
    };

    #[test]
    fn text_and_expressions_are_joined() {
        let value = |text| {
            let template = Template::parse(text, SCOPE).unwrap();
            template.evaluate(&Fixed).unwrap()
        };
        assert_eq!(value("a ${{ n }}-${{n}}").to_text().as_ref(), "a 2-2");
        assert_eq!(value("${{ '}}' }}!").to_text().as_ref(), "}}!");
        assert_eq!(value("${{ n }}").kind(), "Number");
        assert_eq!(value("${{ n }} ").kind(), "String");
        assert_eq!(
            Template::parse("$ {{", SCOPE).unwrap().fixed(),
            Some("$ {{")
        );
        for text in ["", "ü ${{ n }}-${{n}} b", "${{ n }}"] {
            assert_eq!(Template::parse(text, SCOPE).unwrap().source(), text);
        }
    }

    #[test]
    fn errors_count_from_the_start_of_the_text() {
        for (text, message, at) in [
            ("ü ${{ n }} ${{ x }}", "Unrecognized named-value: 'x'", 15),
            ("ü ${{ n", "`${{` has no closing `}}`", 2),
            ("${{ 'a }}", "`${{` has no closing `}}`", 0),
            ("a${{ }}", "`${{ }}` is empty", 1),
        ] {
            let error = Template::parse(text, SCOPE).unwrap_err();
            assert_eq!((error.message.as_str(), error.at), (message, Some(at)));
        }
    }

    #[test]
    fn a_condition_may_stand_with_or_without_braces() {
        for (text, checks_status) in [
            ("n == 2", false),
            ("${{ n == 2 }}", false),
            ("${{ n == 2 }}\n", false),
            ("n && !Failure()", true),
            ("${{ failure() }}", true),
        ] {
            let condition = Condition::parse(text, SCOPE).unwrap();
            assert_eq!(condition.checks_status, checks_status, "{text}");
            assert_eq!(condition.source, text);
        }
        let error = Condition::parse("${{ n }} == 3", SCOPE).unwrap_err();
        assert!(error.message.contains("always true"));
    }
}
