// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `strategy`: running a job several times with different values.

use crate::expr::{Env, Error, Expr, Object, Scope, Value};
use crate::reader::Reader;
use crate::schema::STRATEGY;
use crate::yaml::{Content, Node};
use crate::{Problem, Setting, Template, scopes};

#[derive(Debug, Clone)]
pub struct Strategy {
    /// A mapping with the values by name, `include`, and `exclude`.
    pub matrix: Option<Data>,
    /// Whether one failure cancels the others.
    pub fail_fast: Setting<bool>,
    pub max_parallel: Option<Setting<u32>>,
}

impl Default for Strategy {
    fn default() -> Self {
        Self {
            matrix: None,
            fail_fast: Setting::Fixed(true),
            max_parallel: None,
        }
    }
}

/// A value of the file that may contain expressions.
#[derive(Debug, Clone)]
pub enum Data {
    Value(Value),
    Text(Template),
    List(Vec<Data>),
    Map(Vec<(String, Data)>),
}

impl Data {
    fn read(node: &Node, scope: Scope<'_>, reader: &mut Reader) -> Option<Self> {
        Some(match &node.content {
            Content::Scalar(scalar) if scalar.text.contains("${{") => {
                Self::Text(reader.template(node, "a value", scope)?)
            }
            Content::Scalar(scalar) => {
                let text = scalar.value.to_text();
                // 3.10 is the number 3.1, and 2.0 is 2. Other ways to
                // write a number, such as 1e3, are meant as numbers.
                let without_zeros = scalar.text.trim_end_matches('0').trim_end_matches('.');
                if let Value::Number(_) = scalar.value
                    && scalar.text.contains('.')
                    && without_zeros == text.as_ref()
                    && scalar.text != text.as_ref()
                {
                    let message = format!(
                        "`{0}` is the number {text}; write `'{0}'` to keep it as it is",
                        scalar.text
                    );
                    reader.problems.push(Problem::warning(node.at, message));
                }
                Self::Value(scalar.value.clone())
            }
            Content::List(items) => {
                let items = items.iter().filter_map(|n| Self::read(n, scope, reader));
                Self::List(items.collect())
            }
            Content::Map(entries) => {
                let entries = entries.iter().filter_map(|(key, node)| {
                    Some((key.name.clone(), Self::read(node, scope, reader)?))
                });
                Self::Map(entries.collect())
            }
        })
    }

    pub fn evaluate(&self, env: &impl Env) -> Result<Value, Error> {
        Ok(match self {
            Self::Value(value) => value.clone(),
            Self::Text(text) => text.evaluate(env)?,
            Self::List(items) => {
                let items: Result<Vec<_>, _> = items.iter().map(|i| i.evaluate(env)).collect();
                items?.into()
            }
            Self::Map(entries) => {
                let entries = entries
                    .iter()
                    .map(|(name, value)| Ok((name.as_str(), value.evaluate(env)?)));
                entries.collect::<Result<Object, Error>>()?.into()
            }
        })
    }

    /// Whether what it is shows only once its expression is computed.
    fn computed(&self) -> Option<&Expr> {
        match self {
            Self::Text(text) => text.single(),
            _ => None,
        }
    }
}

impl Strategy {
    pub(crate) fn read(node: &Node, reader: &mut Reader) -> Self {
        let mut strategy = Self::default();
        let fields = reader.fields(node, &STRATEGY);
        strategy.matrix = fields.get("matrix").and_then(|n| read_matrix(n, reader));
        if let Some(node) = fields.get("fail-fast")
            && let Some(value) = reader.boolean_setting(node, "`fail-fast`", scopes::JOB_START)
        {
            strategy.fail_fast = value;
        }
        strategy.max_parallel = fields
            .get("max-parallel")
            .and_then(|n| reader.count_setting(n, "`max-parallel`", scopes::JOB_START));
        strategy
    }

    /// The names `matrix` has; none if only the run shows them.
    pub(crate) fn names(&self) -> Option<Vec<&str>> {
        let entries = match &self.matrix {
            None => return Some(Vec::new()),
            Some(Data::Map(entries)) => entries,
            Some(_) => return None,
        };
        let mut names = Vec::new();
        for (name, value) in entries {
            match (name.as_str(), value) {
                ("exclude", _) => {}
                ("include", Data::List(rows)) => {
                    for row in rows {
                        let Data::Map(row) = row else {
                            return None;
                        };
                        names.extend(row.iter().map(|(name, _)| name.as_str()));
                    }
                }
                ("include", _) => return None,
                (name, _) => names.push(name),
            }
        }
        Some(names)
    }
}

fn read_matrix(node: &Node, reader: &mut Reader) -> Option<Data> {
    let matrix = Data::read(node, scopes::JOB_START, reader)?;
    if matrix.computed().is_some() {
        return Some(matrix);
    }
    let (Data::Map(values), Content::Map(_)) = (&matrix, &node.content) else {
        let message = "`matrix` must be a mapping of lists or an expression";
        reader.error(node.at, message);
        return None;
    };
    if values.is_empty() {
        reader.error(node.at, "`matrix` needs values");
    }
    // Both in the same order; a value with an error is missing in one.
    let mut values = values.iter().peekable();
    for (key, node) in reader.named_entries(node, "`matrix`") {
        let Some((_, value)) = values.next_if(|(name, _)| *name == key.name) else {
            continue;
        };
        let rows = matches!(key.name.as_str(), "include" | "exclude");
        let fits = match value {
            Data::List(items) if rows => items
                .iter()
                .all(|item| matches!(item, Data::Map(_)) || item.computed().is_some()),
            Data::List(items) => !items.is_empty(),
            other => other.computed().is_some(),
        };
        if !fits {
            let kind = if rows {
                "a list of mappings"
            } else {
                "a list with at least one value"
            };
            let message = format!("`{}` must be {kind} or an expression", key.name);
            reader.error(node.at, message);
        }
    }
    Some(matrix)
}
