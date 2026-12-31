use super::{
    common::{Link, Name, Page, PageQuery, Permission, RepoRef, Sha},
    repo_api::{RepoApi, encode, query},
    repos::{Access, read_repo},
    runs::change,
    session::ActionName,
};
use crate::{
    approvals, audit,
    error::{ApiError, ApiResult, ErrorCode},
    extract::{self, Path, Query},
    github::GitHubError,
    sessions::SignedIn,
    workflow_file,
};
use axum::{Json, http::StatusCode};
use base64::{
    Engine,
    alphabet::STANDARD,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Serialize, ToSchema)]
pub struct Workflow {
    pub id: u64,
    pub repo: RepoRef,
    pub name: String,
    pub path: String,
    pub enabled: bool,
    pub url: Link,
}

/// What a start form needs. It can differ between branches, because it comes from the workflow file.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowForm {
    pub r#ref: String,
    pub can_start: Permission,
    pub inputs: Vec<WorkflowInput>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowInput {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
    pub field: InputField,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputField {
    String {
        default: Option<String>,
    },
    Number {
        default: Option<f64>,
    },
    Boolean {
        default: bool,
    },
    Choice {
        options: Vec<String>,
        default: Option<String>,
    },
    /// The value is the name of one of the repo's environments.
    Environment {
        default: Option<String>,
    },
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPath {
    pub owner: Name,
    pub name: Name,
    pub workflow_id: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct WorkflowFormQuery {
    /// A branch or tag. Leave it out for the default branch.
    pub r#ref: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchBody {
    /// A branch or tag.
    pub r#ref: String,
    /// GitHub allows at most 25.
    #[serde(default)]
    pub inputs: BTreeMap<String, InputValue>,
}

#[derive(Debug, PartialEq, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum InputValue {
    Text(String),
    Number(f64),
    Flag(bool),
}

impl InputValue {
    /// GitHub passes every value on as text.
    fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Number(number) => number.to_string(),
            Self::Flag(flag) => flag.to_string(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dispatched {
    pub run_id: u64,
}

/// The names of branches and inputs are not longer than this.
const LONGEST_NAME: usize = 255;

#[derive(Deserialize)]
struct GitHubWorkflow {
    id: u64,
    name: String,
    path: String,
    state: String,
    html_url: String,
}

impl GitHubWorkflow {
    /// GitHub has several states for a workflow that is switched off.
    fn is_enabled(&self) -> bool {
        self.state == "active"
    }

    fn convert(self, repo: &RepoRef) -> Option<Workflow> {
        Some(Workflow {
            enabled: self.is_enabled(),
            id: self.id,
            repo: repo.clone(),
            name: self.name,
            path: self.path,
            url: Link::new(&self.html_url)?,
        })
    }
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/workflows",
    params(RepoRef, PageQuery),
    responses((status = 200, body = Page<Workflow>))
)]
pub async fn list_workflows(
    person: SignedIn,
    Path(path): Path<RepoRef>,
    Query(input): Query<PageQuery>,
) -> ApiResult<Json<Page<Workflow>>> {
    #[derive(Deserialize)]
    struct Workflows {
        workflows: Vec<GitHubWorkflow>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let convert = |list: Workflows| {
        let known = list.workflows.into_iter().filter(|workflow| workflow.state != "deleted");
        known.filter_map(|workflow| workflow.convert(&api.repo)).collect()
    };
    let page = api.list("/actions/workflows", &[], 100, input.cursor.as_deref(), convert);
    Ok(Json(page.await?))
}

/// A file, as GitHub sends it.
#[derive(Deserialize)]
struct File {
    /// Empty for a large file.
    content: String,
}

impl File {
    fn text(self) -> ApiResult<String> {
        // GitHub breaks the text into lines.
        let content: String = self.content.split_whitespace().collect();
        let config =
            GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
        let bytes = GeneralPurpose::new(&STANDARD, config)
            .decode(content)
            .map_err(|error| GitHubError::Unexpected(error.to_string()))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Reads a text file at a branch or tag. Gives nothing if either does not exist.
pub async fn read_file(api: &RepoApi, path: &str, reference: &str) -> ApiResult<Option<String>> {
    let path = path.split('/').map(encode).collect::<Vec<_>>().join("/");
    let file = format!("/contents/{path}?{}", query(&[("ref", Some(reference))]));
    match api.get::<File>(&file).await {
        Err(error) if error.code == ErrorCode::NotFound => Ok(None),
        file => file?.text().map(Some),
    }
}

/// Reads a text file by the ID that Git gives to its content.
pub async fn read_blob(api: &RepoApi, sha: &Sha) -> ApiResult<String> {
    api.get::<File>(&format!("/git/blobs/{}", &**sha)).await?.text()
}

/// Describe the form that starts a workflow.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/form",
    params(WorkflowPath, WorkflowFormQuery),
    responses((status = 200, body = WorkflowForm))
)]
pub async fn get_workflow_form(
    person: SignedIn,
    Path(path): Path<WorkflowPath>,
    Query(input): Query<WorkflowFormQuery>,
) -> ApiResult<Json<WorkflowForm>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let address = format!("/actions/workflows/{}", path.workflow_id);
    let (repo, workflow) = tokio::try_join!(read_repo(&api), api.get::<GitHubWorkflow>(&address))?;
    let reference = input.r#ref.unwrap_or_else(|| repo.default_branch.clone());

    let rules = async {
        match approvals::read_head(&api, &repo.default_branch).await? {
            Some(head) => approvals::load_rules(&api, &head).await,
            None => Ok(None),
        }
    };
    let (file, rules) = tokio::try_join!(read_file(&api, &workflow.path, &reference), rules)?;
    let needs_approval = matches!(rules, Some(Ok(rules)) if rules.uses_workflow(&workflow.path));

    let (inputs, problem) = match file {
        None => (Vec::new(), Some(format!("{reference} does not have this workflow"))),
        Some(text) => match workflow_file::inputs(&text) {
            Ok(inputs) => (inputs, None),
            Err(problem) => (Vec::new(), Some(problem.to_string())),
        },
    };
    let switched_off = &api.person.state.settings.disabled_actions;
    let reason = if switched_off.contains(&ActionName::WorkflowDispatch) {
        Some("Starting workflows is switched off here".into())
    } else if repo.archived {
        Some("This repo is archived".into())
    } else if repo.access < Access::Write {
        Some("You need write access to this repo".into())
    } else if !workflow.is_enabled() {
        Some("This workflow is disabled".into())
    } else if needs_approval {
        Some("This workflow needs an approval. Ask for a deployment under Environments".into())
    } else {
        problem
    };
    Ok(Json(WorkflowForm { r#ref: reference, can_start: Permission::unless(reason), inputs }))
}

/// Starts a workflow, given by its ID or the name of its file. Gives the ID of the run.
pub async fn start(api: &RepoApi, workflow: &str, request: &Value) -> ApiResult<u64> {
    #[derive(Deserialize)]
    struct Started {
        workflow_run_id: u64,
    }
    let workflow = format!("/actions/workflows/{workflow}");
    let answer = api.send(Method::POST, &format!("{workflow}/dispatches"), Some(request)).await;
    let response = match answer {
        // GitHub gives this for a disabled workflow too.
        Err(error) if error.code == ErrorCode::InvalidRequest => {
            let workflow = api.get::<GitHubWorkflow>(&workflow).await;
            if workflow.is_ok_and(|workflow| !workflow.is_enabled()) {
                return Err(ApiError::new(ErrorCode::Conflict, "This workflow is disabled"));
            }
            return Err(error);
        }
        answer => answer?,
    };
    let started: Started = response.json().await.map_err(GitHubError::from)?;
    Ok(started.workflow_run_id)
}

/// Start a workflow.
#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/dispatch",
    params(WorkflowPath),
    request_body = DispatchBody,
    responses((status = 200, body = Dispatched))
)]
pub async fn dispatch_workflow(
    person: SignedIn,
    Path(path): Path<WorkflowPath>,
    extract::Json(body): extract::Json<DispatchBody>,
) -> ApiResult<Json<Dispatched>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    // The names go into the record even if GitHub then refuses them, so they cannot be endless.
    if body.inputs.len() > 25 || body.inputs.keys().any(|name| name.len() > LONGEST_NAME) {
        return Err(ApiError::new(ErrorCode::InvalidRequest, "These are too many inputs"));
    }
    if body.r#ref.len() > LONGEST_NAME {
        return Err(ApiError::new(ErrorCode::InvalidRequest, "The name of the branch is too long"));
    }
    let details = json!({
        "workflowId": path.workflow_id,
        "ref": &body.r#ref,
        // Without the values, because someone could type a password into the wrong field.
        "inputs": body.inputs.keys().collect::<Vec<_>>(),
    });
    let inputs: BTreeMap<_, _> =
        body.inputs.into_iter().map(|(name, value)| (name, value.into_text())).collect();
    let request = json!({ "ref": body.r#ref, "inputs": inputs });

    let repo = api.clone();
    let work = async move {
        let run_id = start(&api, &path.workflow_id.to_string(), &request).await?;
        Ok(Dispatched { run_id })
    };
    Ok(Json(audit::change(&repo, ActionName::WorkflowDispatch, details, work).await?))
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/enable",
    params(WorkflowPath),
    responses((status = 204))
)]
pub async fn enable_workflow(
    person: SignedIn,
    Path(path): Path<WorkflowPath>,
) -> ApiResult<StatusCode> {
    set_enabled(person, path, ActionName::WorkflowEnable, "enable").await
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/disable",
    params(WorkflowPath),
    responses((status = 204))
)]
pub async fn disable_workflow(
    person: SignedIn,
    Path(path): Path<WorkflowPath>,
) -> ApiResult<StatusCode> {
    set_enabled(person, path, ActionName::WorkflowDisable, "disable").await
}

async fn set_enabled(
    person: SignedIn,
    path: WorkflowPath,
    action: ActionName,
    how: &str,
) -> ApiResult<StatusCode> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let address = format!("/actions/workflows/{}/{how}", path.workflow_id);
    change(api, action, json!({ "workflowId": path.workflow_id }), Method::PUT, address).await
}
