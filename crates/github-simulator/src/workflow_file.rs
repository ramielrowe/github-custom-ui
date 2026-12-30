use serde::Deserialize;
use serde_json::{Map, Value};

/// The parts of a workflow file that shape a run. Expressions, matrices and `needs` are not acted out.
#[derive(Deserialize)]
pub struct WorkflowFile {
    pub name: Option<String>,
    on: Value,
    #[serde(default)]
    jobs: serde_json::Map<String, Value>,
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

impl WorkflowFile {
    pub fn parse(path: &str, text: &str) -> Self {
        serde_saphyr::from_str(text)
            .unwrap_or_else(|error| panic!("{path} is not a workflow: {error}"))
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
        self.trigger("push").is_some_and(|settings| match settings["branches"].as_array() {
            Some(branches) => branches.iter().any(|each| each == branch),
            None => true,
        })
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
            let allowed = input["options"].as_array().filter(|_| input["type"] == "choice")?;
            let value = value.filter(|value| !allowed.contains(value))?;
            Some(format!(
                "Provided value '{value}' for input '{name}' not in the list of allowed values"
            ))
        })
    }
}
