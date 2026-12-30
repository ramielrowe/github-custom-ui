use serde::Deserialize;
use serde_json::{Map, Value};

/// The parts of a workflow file that shape a run. Expressions, matrices and `needs` are not acted out.
#[derive(Deserialize)]
pub struct WorkflowFile {
    pub name: Option<String>,
    on: Value,
    jobs: Map<String, Value>,
}

pub struct JobPlan {
    pub name: String,
    pub environment: Option<String>,
    pub steps: Vec<String>,
}

pub fn is_workflow_path(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

/// GitHub passes every input on as text.
fn as_text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

impl WorkflowFile {
    pub fn parse(path: &str, text: &str) -> Self {
        let file: Self = serde_saphyr::from_str(text)
            .unwrap_or_else(|error| panic!("{path} is not a workflow: {error}"));
        assert!(!file.jobs.is_empty(), "{path} has no jobs");
        file
    }

    /// The settings of a trigger, or none when the workflow does not have it.
    fn trigger(&self, event: &str) -> Option<&Value> {
        match &self.on {
            Value::String(only) => (only == event).then_some(&Value::Null),
            Value::Array(events) => events.iter().any(|each| each == event).then_some(&Value::Null),
            Value::Object(events) => events.get(event),
            _ => None,
        }
    }

    pub fn starts_on_push(&self, branch: &str) -> bool {
        let Some(settings) = self.trigger("push") else { return false };
        let nothing = Map::new();
        let filters = settings.as_object().unwrap_or(&nothing);
        // Better to stop a test than to start the wrong runs.
        let unsupported = filters.keys().find(|name| *name != "branches");
        assert!(
            unsupported.is_none(),
            "the simulator does not support the push filter {unsupported:?}"
        );
        let names: Vec<&str> = match filters.get("branches") {
            None => return true,
            Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
            Some(name) => vec![name.as_str().unwrap_or_default()],
        };
        let pattern = names.iter().find(|name| name.contains(['*', '?', '[', '!', '+']));
        assert!(pattern.is_none(), "the simulator does not support the branch pattern {pattern:?}");
        names.contains(&branch)
    }

    pub fn jobs(&self) -> Vec<JobPlan> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        self.jobs
            .iter()
            .map(|(id, job)| JobPlan {
                name: text(&job["name"]).unwrap_or_else(|| id.clone()),
                environment: text(&job["environment"])
                    .or_else(|| text(&job["environment"]["name"])),
                steps: job["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|step| {
                        let command = || {
                            let command =
                                step["uses"].as_str().or(step["run"].as_str()).unwrap_or_default();
                            format!("Run {}", command.lines().next().unwrap_or_default())
                        };
                        text(&step["name"]).unwrap_or_else(command)
                    })
                    .collect(),
            })
            .collect()
    }

    /// GitHub's complaint about starting this workflow by hand, if it has one.
    pub fn dispatch_problem(&self, inputs: &Map<String, Value>) -> Option<String> {
        let Some(settings) = self.trigger("workflow_dispatch") else {
            return Some("Workflow does not have 'workflow_dispatch' trigger".into());
        };
        if inputs.len() > 25 {
            return Some("A dispatch can have at most 25 inputs".into());
        }
        let nothing = Map::new();
        let known = settings["inputs"].as_object().unwrap_or(&nothing);
        let unexpected: Vec<_> = inputs.keys().filter(|name| !known.contains_key(*name)).collect();
        if !unexpected.is_empty() {
            return Some(format!("Unexpected inputs provided: {unexpected:?}"));
        }
        known.iter().find_map(|(name, input)| {
            let value = inputs.get(name).or(input.get("default"));
            let empty = value.is_none_or(|value| value.is_null() || value == "");
            if input["required"] == true && empty {
                return Some(format!("Required input '{name}' not provided"));
            }
            let value = value.filter(|value| !value.is_null()).map(as_text)?;
            let fits = match input["type"].as_str() {
                Some("choice") => input["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|option| as_text(option) == value),
                Some("boolean") => value == "true" || value == "false",
                Some("number") => value.parse::<f64>().is_ok(),
                _ => true,
            };
            (!fits).then(|| format!("Provided value '{value}' for input '{name}' is not allowed"))
        })
    }
}
