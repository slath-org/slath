// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The inputs of a run that somebody starts by hand.

use std::collections::BTreeMap;

use crate::expr::{Object, Value};
use crate::trigger::{Input, InputKind};

/// Why a run can't start with an input as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputProblem {
    pub name: String,
    pub message: String,
}

/// The value of every declared input, typed: what was given, else its
/// default. Whatever doesn't fit is named, so that all of it can be
/// corrected at once.
pub fn fill_in(
    declared: &[Input],
    given: &BTreeMap<String, String>,
) -> Result<Object, Vec<InputProblem>> {
    let mut problems = Vec::new();
    let mut values = Object::default();
    for input in declared {
        // An empty field of a form means that nothing was given, except
        // for a text, which may be empty on purpose.
        let is_text = input.kind == InputKind::Text;
        let given = given.get(&input.name).map(String::as_str);
        let given = given.filter(|text| !text.is_empty() || (is_text && !input.required));
        let value = match (given, &input.default) {
            (Some(text), _) => input.kind.read(text),
            (None, Some(default)) => Ok(default.clone()),
            (None, None) if input.required => Err("is required".into()),
            (None, None) => Ok(input.kind.empty()),
        };
        match value {
            Ok(value) => values.insert(&input.name, value),
            Err(message) => problems.push(InputProblem {
                name: input.name.clone(),
                message,
            }),
        }
    }
    let is_unknown = |name: &&String| declared.iter().all(|input| input.name != **name);
    problems.extend(given.keys().filter(is_unknown).map(|name| InputProblem {
        name: name.clone(),
        message: "isn’t an input of this workflow".into(),
    }));
    if problems.is_empty() {
        Ok(values)
    } else {
        Err(problems)
    }
}

impl InputKind {
    /// What an input is if nobody says, as the form shows it.
    fn empty(&self) -> Value {
        match self {
            Self::Text => "".into(),
            Self::Boolean => false.into(),
            Self::Number => Value::Null,
            Self::Choice(options) => options.first().map_or(Value::Null, |o| o.as_str().into()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{Options, parse};

    fn filled(inputs: &str, given: &[(&str, &str)]) -> Result<String, Vec<String>> {
        let text = format!(
            "on: {{workflow_dispatch: {{inputs: {inputs}}}}}\n\
             jobs: {{a: {{runs-on: x, steps: [{{run: x}}]}}}}\n"
        );
        let parsed = parse(&text, &Options::default());
        assert!(parsed.workflow.is_some(), "{inputs}: {:?}", parsed.problems);
        let declared = parsed.workflow.unwrap().on.dispatch.unwrap();
        let given = given.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        match fill_in(&declared, &given.collect()) {
            Ok(values) => Ok(serde_json::to_string(&Value::from(values)).unwrap()),
            Err(problems) => Err(problems
                .into_iter()
                .map(|problem| format!("{} {}", problem.name, problem.message))
                .collect()),
        }
    }

    #[test]
    fn conf_ci_01_dispatch_inputs_get_their_types_and_defaults() {
        let inputs = "{t: {default: x}, b: {type: boolean, default: true}, \
                      n: {type: number, default: 3}, c: {type: choice, options: [p, q], default: q}}";
        let defaults = r#"{"t":"x","b":true,"n":3,"c":"q"}"#;
        assert_eq!(filled(inputs, &[]).unwrap(), defaults);
        let given = [("t", ""), ("b", "false"), ("n", "0.5"), ("c", "p")];
        let all = r#"{"t":"","b":false,"n":0.5,"c":"p"}"#;
        assert_eq!(filled(inputs, &given).unwrap(), all);
        // The empty fields of a form.
        let empty = [("b", ""), ("n", ""), ("c", "")];
        assert_eq!(filled(inputs, &empty).unwrap(), defaults);
        let bare =
            "{t: {}, b: {type: boolean}, n: {type: number}, c: {type: choice, options: [p]}}";
        let nothing = r#"{"t":"","b":false,"n":null,"c":"p"}"#;
        assert_eq!(filled(bare, &[]).unwrap(), nothing);
    }

    #[test]
    fn conf_ci_01_dispatch_names_every_input_that_does_not_fit() {
        let inputs = "{t: {required: true}, b: {type: boolean}, n: {type: number}, \
                      c: {type: choice, options: [p, q]}}";
        let given = [
            ("t", ""),
            ("b", "yes"),
            ("n", "x"),
            ("c", "r"),
            ("T", "x"),
            ("z", ""),
        ];
        assert_eq!(
            filled(inputs, &given).unwrap_err(),
            [
                "t is required",
                "b must be `true` or `false`",
                "n must be a number",
                "c must be one of: p, q",
                "T isn’t an input of this workflow",
                "z isn’t an input of this workflow",
            ]
        );
        let with_default = "{t: {required: true, default: x}}";
        assert_eq!(filled(with_default, &[]).unwrap(), r#"{"t":"x"}"#);
    }
}
