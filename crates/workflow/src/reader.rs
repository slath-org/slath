// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Turns YAML into the parts of a workflow, collecting every problem on
//! the way instead of stopping at the first.

use std::collections::{HashMap, HashSet};

use crate::expr::{Error, Expr, Index, Scope, Value};
use crate::problem::Problems;
use crate::schema::{Place, Support};
use crate::yaml::{Content, Key, Node, Scalar};
use crate::{Condition, Position, Problem, Template};

#[derive(Default)]
pub(crate) struct Reader {
    pub options: Options,
    pub problems: Problems,
    /// Every `context.name` in an expression read so far.
    pub references: Vec<Reference>,
}

/// What the instance decides about workflows.
#[derive(Debug, Clone)]
pub struct Options {
    /// Inputs that an action runs as a script, as action and input. Like
    /// `run`, they can't contain expressions.
    pub script_inputs: Vec<(String, String)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            script_inputs: vec![("actions/github-script".into(), "script".into())],
        }
    }
}

/// An expression reads `context.name`.
pub(crate) struct Reference {
    /// Where its text starts.
    at: Position,
    context: String,
    name: String,
}

/// A value, or an expression that computes it.
#[derive(Debug, Clone)]
pub enum Setting<T> {
    Fixed(T),
    /// An expression with nothing around it.
    Computed(Template),
}

/// Names and their values, in the order of the file.
pub type Values = Vec<(String, Template)>;

/// The entries of a mapping whose keys have been checked.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'n> {
    entries: &'n [(Key, Node)],
    place: &'static Place,
}

impl<'n> Fields<'n> {
    /// The value of a key; none if it's missing or empty.
    pub fn get(self, name: &str) -> Option<&'n Node> {
        self.entry(name).filter(|node| !node.is_null())
    }

    fn entry(self, name: &str) -> Option<&'n Node> {
        debug_assert!(
            matches!(self.place.key(name), Some(key) if matches!(key.support, Support::Yes(_))),
            "{name} isn’t listed for {}",
            self.place.name
        );
        let (_, node) = self.entries.iter().find(|(key, _)| key.name == name)?;
        Some(node)
    }
}

impl Node {
    pub(crate) fn is_null(&self) -> bool {
        matches!(&self.content, Content::Scalar(s) if matches!(s.value, Value::Null))
    }

    pub(crate) fn scalar(&self) -> Option<&Scalar> {
        match &self.content {
            Content::Scalar(scalar) if !self.is_null() => Some(scalar),
            _ => None,
        }
    }
}

impl Reader {
    pub fn error(&mut self, at: Position, message: impl Into<String>) {
        self.problems.push(Problem::error(at, message));
    }

    /// An error of an expression, at its place inside the text.
    pub fn error_in(&mut self, scalar: &Scalar, error: &Error) {
        let at = scalar.position(error.at.unwrap_or_default());
        self.error(at, error.message.as_str());
    }

    /// The entries of a mapping with keys of the file's own choice.
    pub fn entries<'n>(&mut self, node: &'n Node, what: &str) -> &'n [(Key, Node)] {
        match &node.content {
            Content::Map(entries) => entries,
            _ => {
                self.error(node.at, format!("{what} must be a mapping (`key: value`)"));
                &[]
            }
        }
    }

    /// Like [`Self::entries`], for names that expressions use. They don't
    /// tell upper and lower case apart, so one of two such names would
    /// never be found.
    pub fn named_entries<'n>(&mut self, node: &'n Node, what: &str) -> &'n [(Key, Node)] {
        let entries = self.entries(node, what);
        let mut known: HashMap<String, &str> = HashMap::new();
        for (key, _) in entries {
            if let Some(other) = known.insert(key.name.to_lowercase(), &key.name) {
                let message = format!(
                    "`{}` and `{other}` differ only in case, which expressions ignore; \
                     rename one",
                    key.name
                );
                self.error(key.at, message);
            }
        }
        entries
    }

    /// The entries of a mapping with fixed keys. A key that isn't
    /// supported is an error, never ignored.
    pub fn fields<'n>(&mut self, node: &'n Node, place: &'static Place) -> Fields<'n> {
        let entries = self.entries(node, &format!("`{}`", place.name));
        for (key, _) in entries {
            self.check_key(key.at, &key.name, place);
        }
        Fields { entries, place }
    }

    /// Whether a key is supported; if not, that's an error.
    pub fn check_key(&mut self, at: Position, name: &str, place: &Place) -> bool {
        let message = match place.key(name).map(|key| key.support) {
            Some(Support::Yes(_)) => return true,
            Some(Support::No(instead)) => {
                format!("`{name}` isn’t supported in `{}`: {instead}", place.name)
            }
            None => {
                let hint = closest(name, place.supported()).map_or_else(
                    || {
                        let known: Vec<_> =
                            place.supported().map(|key| format!("`{key}`")).collect();
                        format!("it knows {}", known.join(", "))
                    },
                    |key| format!("did you mean `{key}`?"),
                );
                format!("`{}` doesn’t know `{name}`; {hint}", place.name)
            }
        };
        self.error(at, message);
        false
    }

    /// The items of a list, or a single value as a list of one.
    pub fn one_or_more<'n>(&mut self, node: &'n Node) -> &'n [Node] {
        match &node.content {
            Content::List(items) => items,
            _ => std::slice::from_ref(node),
        }
    }

    pub fn list<'n>(&mut self, node: &'n Node, what: &str) -> &'n [Node] {
        match &node.content {
            Content::List(items) => items,
            _ => {
                self.error(node.at, format!("{what} must be a list (`- …`)"));
                &[]
            }
        }
    }

    /// Text without expressions; numbers and truth values as written.
    pub fn text<'n>(&mut self, node: &'n Node, what: &str) -> Option<&'n str> {
        let Some(scalar) = node.scalar() else {
            self.error(node.at, format!("{what} must be text"));
            return None;
        };
        if let Some(offset) = scalar.text.find("${{") {
            let offset = scalar.text[..offset].chars().count();
            let at = scalar.position(offset);
            self.error(at, format!("{what} can’t contain expressions"));
            return None;
        }
        Some(&scalar.text)
    }

    /// Text that may contain expressions.
    pub fn template(&mut self, node: &Node, what: &str, scope: Scope<'_>) -> Option<Template> {
        let Some(scalar) = node.scalar() else {
            self.error(node.at, format!("{what} must be text"));
            return None;
        };
        match Template::parse(&scalar.text, scope) {
            Ok(template) => {
                for expr in template.expressions() {
                    self.remember(scalar, expr);
                }
                Some(template)
            }
            Err(error) => {
                self.error_in(scalar, &error);
                None
            }
        }
    }

    pub fn condition(&mut self, node: &Node, scope: Scope<'_>) -> Option<Condition> {
        let Some(scalar) = node.scalar() else {
            self.error(node.at, "`if` must be an expression");
            return None;
        };
        match Condition::parse(&scalar.text, scope) {
            Ok(condition) => {
                self.remember(scalar, &condition.expr);
                Some(condition)
            }
            Err(error) => {
                self.error_in(scalar, &error);
                None
            }
        }
    }

    /// A value that `fixed` accepts, or an expression with nothing around
    /// it.
    pub fn setting<T>(
        &mut self,
        node: &Node,
        what: &str,
        scope: Scope<'_>,
        kind: &str,
        fixed: impl Fn(&Value) -> Option<T>,
    ) -> Option<Setting<T>> {
        if let Some(value) = node.scalar().and_then(|scalar| fixed(&scalar.value)) {
            return Some(Setting::Fixed(value));
        }
        if node.scalar().is_some_and(|s| s.text.contains("${{")) {
            let template = self.template(node, what, scope)?;
            if template.single().is_some() {
                return Some(Setting::Computed(template));
            }
        }
        self.error(node.at, format!("{what} must be {kind}"));
        None
    }

    pub fn boolean_setting(
        &mut self,
        node: &Node,
        what: &str,
        scope: Scope<'_>,
    ) -> Option<Setting<bool>> {
        let kind = "`true`, `false`, or an expression";
        self.setting(node, what, scope, kind, |value| match value {
            Value::Bool(value) => Some(*value),
            _ => None,
        })
    }

    /// A whole number from 1.
    pub fn count_setting(
        &mut self,
        node: &Node,
        what: &str,
        scope: Scope<'_>,
    ) -> Option<Setting<u32>> {
        let kind = "a whole number from 1 or an expression";
        self.setting(node, what, scope, kind, |value| match value {
            Value::Number(n) => count(*n),
            _ => None,
        })
    }

    /// Names with values that may contain expressions. An empty value is
    /// empty text.
    pub fn values(&mut self, node: &Node, what: &str, scope: Scope<'_>) -> Values {
        let entries = self.entries(node, what);
        self.read_values(entries, what, scope)
    }

    pub fn read_values(&mut self, entries: &[(Key, Node)], what: &str, scope: Scope<'_>) -> Values {
        let mut values = Vec::new();
        for (key, node) in entries {
            if key.name.is_empty() || key.name.contains(|c: char| c == '=' || c.is_control()) {
                let message = format!("`{}` can’t be a name in {what}", key.name);
                self.error(key.at, message);
            }
            let value = if node.is_null() {
                Template::default()
            } else {
                match self.template(node, &format!("`{}`", key.name), scope) {
                    Some(value) => value,
                    None => continue,
                }
            };
            values.push((key.name.clone(), value));
        }
        values
    }

    fn remember(&mut self, scalar: &Scalar, expr: &Expr) {
        let at = scalar.position(0);
        expr.walk(&mut |part| {
            let Expr::Index(of, Index::At(index)) = part else {
                return;
            };
            if let (Expr::Context(context), Expr::Literal(Value::String(name))) = (&**of, &**index)
            {
                self.references.push(Reference {
                    at,
                    context: context.clone(),
                    name: name.to_string(),
                });
            }
        });
    }

    /// Warns of names in a context that will never have a value, among the
    /// references since `start`.
    pub fn check_references<'n>(
        &mut self,
        start: usize,
        context: &str,
        names: impl IntoIterator<Item = &'n str>,
        why: &str,
    ) {
        let names: HashSet<_> = names.into_iter().map(str::to_lowercase).collect();
        for reference in &self.references[start..] {
            if reference.context == context && !names.contains(&reference.name.to_lowercase()) {
                let message = format!("`{context}.{}` is always empty: {why}", reference.name);
                self.problems.push(Problem::warning(reference.at, message));
            }
        }
    }

    pub fn boolean(&mut self, node: &Node, what: &str) -> Option<bool> {
        if let Some(Value::Bool(value)) = node.scalar().map(|s| &s.value) {
            return Some(*value);
        }
        self.error(node.at, format!("{what} must be `true` or `false`"));
        None
    }
}

/// The number as a count, if it's a whole number from 1.
pub(crate) fn count(n: f64) -> Option<u32> {
    let whole = n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(&n);
    // Exact in this range.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    whole.then_some(n as u32)
}

/// The known name that differs least, if it's likely a slip.
fn closest(name: &str, known: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    let name: Vec<char> = name.to_lowercase().replace('_', "-").chars().collect();
    let limit = (name.len() / 3).min(2);
    known
        .map(|key| {
            let key_chars: Vec<char> = key.replace('_', "-").chars().collect();
            (distance(&name, &key_chars), key)
        })
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, key)| key)
}

/// How many characters to add, remove, or change to get from one to the
/// other.
fn distance(a: &[char], b: &[char]) -> usize {
    // Names longer than any key can't be close to one.
    if a.len().abs_diff(b.len()) > 2 {
        return usize::MAX;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let changed = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = changed.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
