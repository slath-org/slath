// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Builds the tree of an expression and checks its names.

use super::lexer::{Lexeme, Token, tokens, unexpected};
use super::{Error, Function, MAX_DEPTH, Value};

/// What an expression may use, which depends on where it stands.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scope<'a> {
    pub contexts: &'a [&'a str],
    /// Functions beyond those that work everywhere, such as `hashFiles`.
    pub functions: &'a [Function],
}

/// A checked expression.
#[derive(Debug, Clone)]
pub enum Expr {
    Literal(Value),
    /// A context, by its name in lower case.
    Context(String),
    Index(Box<Expr>, Index),
    Not(Box<Expr>),
    /// `&&`, or `||` if `any`, over two or more parts.
    Logical {
        any: bool,
        parts: Vec<Expr>,
    },
    Compare(Box<Expr>, Operator, Box<Expr>),
    Call(Function, Vec<Expr>),
}

#[derive(Debug, Clone)]
pub enum Index {
    /// `.*` or `[*]`
    All,
    /// `.name` or `[…]`
    At(Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Expr {
    /// Calls `visit` for this expression and every one inside it.
    pub fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Expr)) {
        visit(self);
        match self {
            Self::Literal(_) | Self::Context(_) => {}
            Self::Index(of, index) => {
                of.walk(visit);
                if let Index::At(index) = index {
                    index.walk(visit);
                }
            }
            Self::Not(of) => of.walk(visit),
            Self::Compare(left, _, right) => {
                left.walk(visit);
                right.walk(visit);
            }
            Self::Logical { parts, .. } | Self::Call(_, parts) => {
                for part in parts {
                    part.walk(visit);
                }
            }
        }
    }
}

/// Reads an expression, without its `${{ }}`. An empty one is `null`.
pub fn parse(input: &str, scope: Scope<'_>) -> Result<Expr, Error> {
    let lexemes = tokens(input)?;
    if lexemes.is_empty() {
        return Ok(Expr::Literal(Value::Null));
    }
    let mut parser = Parser {
        lexemes: &lexemes,
        next: 0,
        depth: 0,
        scope,
    };
    let expr = parser.expression()?;
    match parser.peek() {
        Some(rest) => Err(unexpected(&rest.text, rest.at)),
        None => Ok(expr),
    }
}

struct Parser<'a> {
    lexemes: &'a [Lexeme],
    next: usize,
    depth: usize,
    scope: Scope<'a>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Lexeme> {
        self.lexemes.get(self.next)
    }

    fn at_symbol(&self, symbol: &str) -> bool {
        matches!(self.peek(), Some(l) if matches!(l.token, Token::Symbol(s) if s == symbol))
    }

    fn accept(&mut self, symbol: &str) -> bool {
        let found = self.at_symbol(symbol);
        self.next += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<(), Error> {
        if self.accept(symbol) {
            return Ok(());
        }
        Err(self.unexpected())
    }

    /// The error for what comes next, or for its absence.
    fn unexpected(&self) -> Error {
        match (self.peek(), self.lexemes.last()) {
            (Some(next), _) => unexpected(&next.text, next.at),
            (None, Some(last)) => Error::at(
                format!("Unexpected end of expression: '{}'", last.text),
                last.at,
            ),
            (None, None) => Error::at("Unexpected end of expression", 0),
        }
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            let at = self.peek().or(self.lexemes.last()).map_or(0, |l| l.at);
            return Err(Error::at(
                format!("Exceeded max expression depth {MAX_DEPTH}"),
                at,
            ));
        }
        Ok(())
    }

    fn expression(&mut self) -> Result<Expr, Error> {
        self.enter()?;
        let expr = self.logical(true)?;
        self.depth -= 1;
        Ok(expr)
    }

    /// `||` over `&&` over comparisons.
    fn logical(&mut self, any: bool) -> Result<Expr, Error> {
        let symbol = if any { "||" } else { "&&" };
        let part = |parser: &mut Self| {
            if any {
                parser.logical(false)
            } else {
                parser.equality()
            }
        };
        let first = part(self)?;
        if !self.at_symbol(symbol) {
            return Ok(first);
        }
        self.enter()?;
        let mut parts = vec![first];
        while self.accept(symbol) {
            parts.push(part(self)?);
        }
        self.depth -= 1;
        Ok(Expr::Logical { any, parts })
    }

    fn equality(&mut self) -> Result<Expr, Error> {
        let operators = [("==", Operator::Equal), ("!=", Operator::NotEqual)];
        self.comparison(&operators, |parser| {
            let operators = [
                (">=", Operator::GreaterOrEqual),
                ("<=", Operator::LessOrEqual),
                (">", Operator::Greater),
                ("<", Operator::Less),
            ];
            parser.comparison(&operators, Self::unary)
        })
    }

    fn comparison(
        &mut self,
        operators: &[(&str, Operator)],
        operand: impl Fn(&mut Self) -> Result<Expr, Error>,
    ) -> Result<Expr, Error> {
        let mut left = operand(self)?;
        while let Some((_, operator)) = operators.iter().find(|(symbol, _)| self.accept(symbol)) {
            let right = operand(self)?;
            left = Expr::Compare(Box::new(left), *operator, Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        if !self.accept("!") {
            return self.member();
        }
        self.enter()?;
        let of = self.unary()?;
        self.depth -= 1;
        Ok(Expr::Not(Box::new(of)))
    }

    /// A value and the members reached into: `github.event['number']`.
    fn member(&mut self) -> Result<Expr, Error> {
        let depth = self.depth;
        let grouped = self.at_symbol("(");
        let mut expr = self.primary()?;
        if !grouped && matches!(expr, Expr::Literal(_)) {
            return Ok(expr);
        }
        loop {
            let index = if self.accept("[") {
                let index = if self.accept("*") {
                    Index::All
                } else {
                    Index::At(Box::new(self.expression()?))
                };
                self.expect("]")?;
                self.enter()?;
                index
            } else if self.accept(".") {
                self.enter()?;
                match self.peek().map(|l| &l.token) {
                    Some(Token::Name(name)) => {
                        self.next += 1;
                        Index::At(Box::new(Expr::Literal(name.as_str().into())))
                    }
                    Some(Token::Symbol("*")) => {
                        self.next += 1;
                        Index::All
                    }
                    _ => return Err(self.unexpected()),
                }
            } else {
                break;
            };
            expr = Expr::Index(Box::new(expr), index);
        }
        self.depth = depth;
        Ok(expr)
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let Some(lexeme) = self.peek() else {
            return Err(self.unexpected());
        };
        let literal = match &lexeme.token {
            Token::Null => Value::Null,
            Token::Bool(value) => (*value).into(),
            Token::Number(value) => (*value).into(),
            Token::Text(value) => value.as_str().into(),
            Token::Name(name) => {
                self.next += 1;
                return self.name(name, lexeme.at);
            }
            Token::Symbol("(") => {
                self.next += 1;
                let expr = self.expression()?;
                self.expect(")")?;
                return Ok(expr);
            }
            Token::Symbol(_) => return Err(self.unexpected()),
        };
        self.next += 1;
        Ok(Expr::Literal(literal))
    }

    fn name(&mut self, name: &str, at: usize) -> Result<Expr, Error> {
        if !self.accept("(") {
            let known = self.scope.contexts.iter();
            return match known.into_iter().find(|c| c.eq_ignore_ascii_case(name)) {
                Some(context) => Ok(Expr::Context(context.to_lowercase())),
                None => Err(Error::at(format!("Unrecognized named-value: '{name}'"), at)),
            };
        }
        let mut arguments = Vec::new();
        if !self.accept(")") {
            arguments.push(self.expression()?);
            while !self.accept(")") {
                self.expect(",")?;
                arguments.push(self.expression()?);
            }
        }
        let function = Function::named(name)
            .filter(|f| f.works_everywhere() || self.scope.functions.contains(f))
            .ok_or_else(|| Error::at(format!("Unrecognized function: '{name}'"), at))?;
        function
            .check_count(arguments.len())
            .map_err(|problem| Error::at(format!("{problem}: '{name}'"), at))?;
        Ok(Expr::Call(function, arguments))
    }
}
