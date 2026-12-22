// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Computes the value of an expression.

use std::cmp::Ordering;

use super::functions::{call, size, too_large};
use super::{Error, Expr, Function, Index, MAX_MEMORY, Operator, Value};

/// What an expression sees.
pub trait Env {
    /// A context by its name in lower case; `null` if there's none.
    fn context(&self, name: &str) -> Value;

    /// A function that depends on the job, such as `success`.
    fn call(&self, function: Function, arguments: &[Value]) -> Result<Value, String>;
}

impl Expr {
    /// Computes the value. What it makes is limited by [`MAX_MEMORY`].
    pub fn evaluate(&self, env: &impl Env) -> Result<Value, Error> {
        let mut evaluation = Evaluation {
            env,
            room: MAX_MEMORY,
        };
        evaluation.value(self).map(Found::into_value)
    }
}

/// The result of a part. What `.*` selected stays apart from an ordinary
/// array: a further `.name` then reaches into each of its items.
enum Found {
    One(Value),
    Many(Vec<Value>),
}

impl Found {
    fn into_value(self) -> Value {
        match self {
            Self::One(value) => value,
            Self::Many(values) => values.into(),
        }
    }
}

struct Evaluation<'a, E> {
    env: &'a E,
    /// How much more text may be held.
    room: usize,
}

impl<E: Env> Evaluation<'_, E> {
    fn value(&mut self, expr: &Expr) -> Result<Found, Error> {
        Ok(Found::One(match expr {
            Expr::Literal(value) => value.clone(),
            Expr::Context(name) => self.env.context(name),
            Expr::Not(of) => (!self.one(of)?.is_truthy()).into(),
            Expr::Logical { any, parts } => {
                let mut value = Value::Null;
                for part in parts {
                    value = self.one(part)?;
                    if value.is_truthy() == *any {
                        break;
                    }
                }
                value
            }
            Expr::Compare(left, operator, right) => {
                let (left, right) = (self.one(left)?, self.one(right)?);
                compare(&left, *operator, &right).into()
            }
            Expr::Call(function, arguments) => self.call(*function, arguments)?,
            Expr::Index(of, index) => return self.index(of, index),
        }))
    }

    fn one(&mut self, expr: &Expr) -> Result<Value, Error> {
        self.value(expr).map(Found::into_value)
    }

    fn call(&mut self, function: Function, arguments: &[Expr]) -> Result<Value, Error> {
        let room = self.room;
        let arguments = arguments
            .iter()
            .map(|a| self.one(a))
            .collect::<Result<Vec<_>, _>>()?;
        let value = if function.works_everywhere() {
            call(function, &arguments, self.room)?
        } else {
            self.env
                .call(function, &arguments)
                .map_err(Error::evaluation)?
        };
        // The result takes the place of the arguments.
        let taken = match &value {
            Value::String(text) => size(text),
            _ => 0,
        };
        self.room = room.checked_sub(taken).ok_or_else(too_large)?;
        Ok(value)
    }

    fn index(&mut self, of: &Expr, index: &Index) -> Result<Found, Error> {
        let of = self.value(of)?;
        Ok(match index {
            Index::All => Found::Many(match of {
                Found::One(value) => members(&value),
                Found::Many(values) => values.iter().flat_map(members).collect(),
            }),
            Index::At(index) => {
                let index = self.one(index)?;
                match of {
                    Found::One(value) => Found::One(member(&value, &index).unwrap_or(Value::Null)),
                    Found::Many(values) => {
                        Found::Many(values.iter().filter_map(|v| member(v, &index)).collect())
                    }
                }
            }
        })
    }
}

fn members(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.to_vec(),
        Value::Object(object) => object.iter().map(|(_, value)| value.clone()).collect(),
        _ => Vec::new(),
    }
}

fn member(value: &Value, index: &Value) -> Option<Value> {
    match value {
        Value::Object(object) if index.is_primitive() => object.get(&index.to_text()).cloned(),
        Value::Array(items) => {
            let index = index.to_number();
            // Fractions are cut; the cast is exact for any index in range.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let index = (index >= 0.0 && index.is_finite()).then_some(index as usize)?;
            items.get(index).cloned()
        }
        _ => None,
    }
}

fn compare(left: &Value, operator: Operator, right: &Value) -> bool {
    let equal = || left.loosely_equals(right);
    let ordered = |wanted| left.compare(right) == Some(wanted);
    match operator {
        Operator::Equal => equal(),
        Operator::NotEqual => !equal(),
        Operator::Less => ordered(Ordering::Less),
        Operator::Greater => ordered(Ordering::Greater),
        Operator::LessOrEqual => equal() || ordered(Ordering::Less),
        Operator::GreaterOrEqual => equal() || ordered(Ordering::Greater),
    }
}
