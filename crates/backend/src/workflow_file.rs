//! The part of a workflow file that says how people can start it.

use crate::api::workflows::{InputField, WorkflowInput};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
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

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, Problem> {
    // Like GitHub, this takes only `true` and `false` as booleans, and `yes` or `on` as text.
    // The parser takes a few more things for numbers than GitHub does, such as `1_000`. A decimal that is
    // too large becomes nothing, so that it does not spoil the rest of the form.
    let options = serde_saphyr::options! {
        strict_booleans: true,
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    serde_saphyr::from_str_with_options(text, options).map_err(|_| Problem::Invalid)
}

/// The inputs that the workflow asks for when someone starts it.
pub fn inputs(text: &str) -> Result<Vec<WorkflowInput>, Problem> {
    let file: File = parse(text)?;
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

/// What a workflow file says about deployments.
#[derive(Debug, PartialEq, Eq)]
pub struct Deployments {
    pub start: Start,
    pub jobs: Vec<DeployJob>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    ByHand,
    /// It needs a value for this input, which an approval does not have.
    NeedsInput(String),
    NotByHand,
}

/// A job that deploys, or could.
#[derive(Debug, PartialEq, Eq)]
pub struct DeployJob {
    pub id: String,
    pub target: Target,
    pub gaps: Vec<Gap>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Environment(String),
    /// Known only once the job runs, such as from an input.
    Any,
}

/// Something about a job that lets it deploy what was not approved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// The workflow that it uses is in another repo, so nobody looked at it.
    OtherRepo,
    NoCheck,
    RunsBeforeCheck,
    /// A later step runs even when the check says no.
    RunsAnyway,
    OtherCommit,
}

/// The folder that holds the step, wherever a team keeps its copy.
const CHECK: &str = "check-approval";

pub fn deployments(text: &str) -> Result<Deployments, Problem> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        jobs: IndexMap<String, Value>,
    }
    let start = match inputs(text) {
        Ok(inputs) => {
            let missing = inputs.into_iter().find(|input| input.required && !input.has_default());
            missing.map_or(Start::ByHand, |input| Start::NeedsInput(input.name))
        }
        Err(Problem::NoTrigger) => Start::NotByHand,
        Err(problem) => return Err(problem),
    };
    let file: File = parse(text)?;
    let jobs = file.jobs.into_iter().filter_map(|(id, job)| DeployJob::read(id, &job)).collect();
    Ok(Deployments { start, jobs })
}

impl WorkflowInput {
    fn has_default(&self) -> bool {
        match &self.field {
            InputField::Boolean { .. } => true,
            InputField::Number { default } => default.is_some(),
            InputField::String { default }
            | InputField::Choice { default, .. }
            | InputField::Environment { default } => {
                default.as_ref().is_some_and(|text| !text.is_empty())
            }
        }
    }
}

impl DeployJob {
    fn read(id: String, job: &Value) -> Option<Self> {
        // A workflow of the same repo is looked at by itself.
        if job["uses"].as_str().is_some_and(|workflow| !workflow.starts_with("./")) {
            return Some(Self { id, target: Target::Any, gaps: vec![Gap::OtherRepo] });
        }
        let environment = match &job["environment"] {
            Value::Object(settings) => settings.get("name").cloned().unwrap_or_default(),
            name => name.clone(),
        };
        let environment = as_text(environment)?;
        let is_open = environment.contains("${{");
        let target = if is_open { Target::Any } else { Target::Environment(environment) };

        let steps = job["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
        let is_check = |step: &Value| {
            let action = step["uses"].as_str().unwrap_or_default();
            let action = action.split('@').next().unwrap_or_default().trim_end_matches('/');
            // A step that can be skipped, or may fail, stops nothing.
            let always = step["if"].is_null()
                && matches!(step["continue-on-error"], Value::Null | Value::Bool(false));
            action.rsplit('/').next() == Some(CHECK) && always
        };
        let Some(check) = steps.iter().position(is_check) else {
            return Some(Self { id, target, gaps: vec![Gap::NoCheck] });
        };
        let (before, after) = (&steps[..check], &steps[check + 1..]);
        let runs_anyway = |step: &Value| {
            // GitHub ignores case and spaces here.
            let condition = step["if"].as_str().unwrap_or_default().to_lowercase();
            let condition: String = condition.split_whitespace().collect();
            let words = ["always()", "failure()", "cancelled()", "!success()"];
            words.iter().any(|word| condition.contains(word))
        };
        // Gets the folder with the step, if the repo has a copy.
        let is_checkout = |step: &Value| {
            step["uses"].as_str().is_some_and(|action| action.starts_with("actions/checkout@"))
        };
        let gaps = [
            (!before.iter().all(is_checkout), Gap::RunsBeforeCheck),
            (after.iter().any(runs_anyway), Gap::RunsAnyway),
            (!json!(after).to_string().contains(".outputs.sha"), Gap::OtherCommit),
        ];
        let gaps = gaps.into_iter().filter(|(is_there, _)| *is_there).map(|(_, gap)| gap);
        Some(Self { id, target, gaps: gaps.collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_jobs_are_found_with_their_check() {
        let file = "
on: { workflow_dispatch: }
jobs:
  test:
    steps: [{ run: make test }]
  good:
    environment: { name: production, url: 'https://example.com' }
    steps:
      - { id: approval, uses: acme/actions/check-approval@v1, with: { url: x } }
      - { uses: actions/checkout@v7, with: { ref: '${{ steps.approval.outputs.sha }}' } }
  copied:
    environment: production
    steps: [{ uses: ./.github/actions/check-approval/ }, { run: ./deploy.sh }]
  none:
    environment: production
    steps: [{ uses: acme/not-check-approval@v1 }, { run: check-approval }]
  skipped:
    environment: '${{ inputs.target }}'
    steps: [{ uses: acme/check-approval@v1, if: false }]
  ignored:
    environment: production
    steps: [{ uses: acme/check-approval@v1, continue-on-error: true }]
  hasty:
    environment: production
    steps:
      - run: ./deploy.sh
      - { id: approval, uses: ./check-approval }
      - { run: './deploy.sh ${{ steps.approval.outputs.sha }}', if: always() }
  sneaky:
    environment: production
    steps:
      - uses: acme/deploy@v1
      - { id: approval, uses: ./check-approval }
      - { run: './deploy.sh ${{ steps.approval.outputs.sha }}', if: '! Success( )' }
  usual:
    environment: production
    steps:
      - uses: actions/checkout@v7
      - { id: approval, uses: ./check-approval }
      - { run: './deploy.sh ${{ steps.approval.outputs.sha }}' }
  elsewhere:
    uses: acme/other/.github/workflows/deploy.yml@main
  here:
    uses: ./.github/workflows/other.yml
";
        let found = deployments(file).unwrap();
        assert_eq!(found.start, Start::ByHand);
        let production = || Target::Environment("production".into());
        let jobs: Vec<_> =
            found.jobs.into_iter().map(|job| (job.id, job.target, job.gaps)).collect();
        assert_eq!(
            jobs,
            [
                ("good".into(), production(), vec![]),
                ("copied".into(), production(), vec![Gap::OtherCommit]),
                ("none".into(), production(), vec![Gap::NoCheck]),
                ("skipped".into(), Target::Any, vec![Gap::NoCheck]),
                ("ignored".into(), production(), vec![Gap::NoCheck]),
                ("hasty".into(), production(), vec![Gap::RunsBeforeCheck, Gap::RunsAnyway]),
                ("sneaky".into(), production(), vec![Gap::RunsBeforeCheck, Gap::RunsAnyway]),
                ("usual".into(), production(), vec![]),
                ("elsewhere".into(), Target::Any, vec![Gap::OtherRepo]),
            ]
        );
        let other = deployments("on: push\njobs: { a: { runs-on: x, x: 1e999 } }").unwrap();
        assert_eq!(other, Deployments { start: Start::NotByHand, jobs: vec![] });
        assert!(deployments("on: [").is_err());
        let with_inputs = |inputs: &str| {
            let file = format!("on: {{ workflow_dispatch: {{ inputs: {{ {inputs} }} }} }}");
            deployments(&file).unwrap().start
        };
        assert_eq!(with_inputs("a: { required: true, default: x }, b: {}"), Start::ByHand);
        assert_eq!(with_inputs("a: { required: true }"), Start::NeedsInput("a".into()));
    }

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
