//! The part of a workflow file that says how people can start it.

use crate::api::workflows::{InputField, WorkflowInput};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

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
    inputs: Option<IndexMap<String, Option<Input>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    description: Option<String>,
    required: Option<bool>,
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
    let file: File = serde_saphyr::from_str(text).map_err(|_| Problem::Invalid)?;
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
    Ok(inputs.into_iter().map(|(name, input)| input.unwrap_or_default().describe(name)).collect())
}

/// GitHub passes every value on as text.
fn as_text(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text),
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
            description: self.description,
            required: self.required.unwrap_or_default(),
            field,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
