//! The part of a workflow file that says how people can start it.

use crate::api::workflows::{InputField, WorkflowInput};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use serde_saphyr::options::NonFiniteFloatPolicy;

const LARGEST_FORM: usize = 1024 * 1024;

#[derive(Deserialize)]
struct File {
    on: Triggers,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Triggers {
    One(String),
    Several(Vec<String>),
    WithSettings {
        /// The outer option says whether the trigger is there. Its settings can be empty.
        #[serde(default, deserialize_with = "present")]
        workflow_dispatch: Option<Option<Dispatch>>,
    },
}

fn present<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<Dispatch>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

#[derive(Default, Deserialize)]
struct Dispatch {
    /// In the order of the file, because the form shows them that way.
    inputs: Option<IndexMap<Name, Option<Input>>>,
}

/// GitHub also accepts a name such as `1`, which YAML reads as a number.
#[derive(PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Value")]
struct Name(String);

impl TryFrom<Value> for Name {
    type Error = &'static str;

    fn try_from(name: Value) -> Result<Self, Self::Error> {
        as_text(name).map(Self).ok_or("an input has no name")
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    description: Value,
    required: Value,
    r#type: Option<String>,
    default: Value,
    options: Option<Vec<Value>>,
}

#[derive(Debug, thiserror::Error)]
pub enum Problem {
    #[error("The workflow file has a mistake in it")]
    Invalid,
    #[error("This workflow cannot be started by hand")]
    NoTrigger,
}

/// The inputs that the workflow asks for when someone starts it.
pub fn inputs(text: &str) -> Result<Vec<WorkflowInput>, Problem> {
    // Like GitHub, this takes only `true` and `false` as booleans, and `yes` or `on` as text.
    // The parser takes a few more things for numbers than GitHub does, such as `1_000`. A decimal that is
    // too large becomes nothing, so that it does not spoil the rest of the form.
    let options = serde_saphyr::options! {
        strict_booleans: true,
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    let file: File =
        serde_saphyr::from_str_with_options(text, options).map_err(|_| Problem::Invalid)?;
    let by_hand = |event: &str| event == "workflow_dispatch";
    let dispatch = match file.on {
        Triggers::One(event) => by_hand(&event).then(Dispatch::default),
        Triggers::Several(events) => {
            events.iter().any(|event| by_hand(event)).then(Dispatch::default)
        }
        Triggers::WithSettings { workflow_dispatch } => {
            workflow_dispatch.map(Option::unwrap_or_default)
        }
    };
    let inputs = dispatch.ok_or(Problem::NoTrigger)?.inputs.unwrap_or_default();
    let inputs: Vec<_> = inputs
        .into_iter()
        .map(|(name, input)| input.unwrap_or_default().describe(name.0))
        .collect();
    // References inside a file can make a small one very large.
    if json!(inputs).to_string().len() > LARGEST_FORM {
        return Err(Problem::Invalid);
    }
    Ok(inputs)
}

/// GitHub passes every value on as text.
fn as_text(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text),
        // Without a `.0` at the end.
        Value::Number(number) if number.is_f64() => number.as_f64().map(|float| float.to_string()),
        other => Some(other.to_string()),
    }
}

impl Input {
    fn describe(self, name: String) -> WorkflowInput {
        let default = as_text(self.default);
        let field = match self.r#type.as_deref() {
            Some("boolean") => InputField::Boolean { default: default.as_deref() == Some("true") },
            Some("number") => {
                InputField::Number { default: default.and_then(|number| number.parse().ok()) }
            }
            Some("choice") => {
                let options = self.options.unwrap_or_default().into_iter().filter_map(as_text);
                InputField::Choice { options: options.collect(), default }
            }
            Some("environment") => InputField::Environment { default },
            _ => InputField::String { default },
        };
        WorkflowInput {
            name,
            description: as_text(self.description),
            required: as_text(self.required).as_deref() == Some("true"),
            field,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_keep_their_order_and_kind() {
        let file = "
name: Deploy
on:
  schedule: [{ cron: '0 0 * * *' }]
  push: { branches: [main] }
  workflow_dispatch:
    inputs:
      version: { description: What to deploy, required: true, default: 1.5 }
      region: { type: choice, options: [us, eu, 3], default: us }
      dry_run: { type: boolean, default: true }
      count: { type: number, default: 2 }
      target: { type: environment }
      anything:
jobs: {}
";
        assert_eq!(
            json!(inputs(file).unwrap()),
            json!([
                {
                    "name": "version", "description": "What to deploy", "required": true,
                    "field": { "type": "string", "default": "1.5" },
                },
                {
                    "name": "region", "description": null, "required": false,
                    "field": { "type": "choice", "options": ["us", "eu", "3"], "default": "us" },
                },
                {
                    "name": "dry_run", "description": null, "required": false,
                    "field": { "type": "boolean", "default": true },
                },
                {
                    "name": "count", "description": null, "required": false,
                    "field": { "type": "number", "default": 2.0 },
                },
                {
                    "name": "target", "description": null, "required": false,
                    "field": { "type": "environment", "default": null },
                },
                {
                    "name": "anything", "description": null, "required": false,
                    "field": { "type": "string", "default": null },
                },
            ])
        );
    }

    #[test]
    fn unusual_values_are_read_like_github_reads_them() {
        let file = "
on:
  workflow_dispatch:
    inputs:
      1: { description: 5, required: 'true', type: choice, options: [yes, no, 1e3], default: yes }
      two: { description: on, default: 007 }
      three: { default: 12e4567 }
";
        assert_eq!(
            json!(inputs(file).unwrap()),
            json!([
                {
                    "name": "1", "description": "5", "required": true,
                    "field": {
                        "type": "choice", "options": ["yes", "no", "1000"], "default": "yes",
                    },
                },
                {
                    "name": "two", "description": "on", "required": false,
                    "field": { "type": "string", "default": "7" },
                },
                {
                    "name": "three", "description": null, "required": false,
                    "field": { "type": "string", "default": null },
                },
            ])
        );
    }

    #[test]
    fn a_small_file_cannot_make_a_huge_form() {
        let text = "x".repeat(20_000);
        let mut file = format!("text: &text {text}\non:\n  workflow_dispatch:\n    inputs:\n");
        for number in 0..100 {
            file += &format!("      i{number}: {{ description: *text }}\n");
        }
        assert!(matches!(inputs(&file), Err(Problem::Invalid)));
    }

    #[test]
    fn the_trigger_can_be_written_in_several_ways() {
        for on in [
            "workflow_dispatch",
            "[push, workflow_dispatch]",
            "{ workflow_dispatch: }",
            "{ push: , workflow_dispatch: {} }",
            "{ workflow_dispatch: { inputs: } }",
        ] {
            assert!(inputs(&format!("on: {on}")).unwrap().is_empty(), "{on}");
        }
        for on in ["push", "[push]", "{ push: }"] {
            assert!(matches!(inputs(&format!("on: {on}")), Err(Problem::NoTrigger)), "{on}");
        }
        for file in ["", "name: x", "on: [", "on: { workflow_dispatch: { inputs: 3 } }"] {
            assert!(matches!(inputs(file), Err(Problem::Invalid)), "{file}");
        }
    }
}
