use super::common::{Link, Name, Page, PageQuery, Permission, RepoRef};
use crate::{
    error::{ApiError, ApiResult},
    extract::{self, Path, Query},
};
use axum::{Json, http::StatusCode};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dispatched {
    pub run_id: u64,
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/workflows",
    params(RepoRef, PageQuery),
    responses((status = 200, body = Page<Workflow>))
)]
pub async fn list_workflows(
    _path: Path<RepoRef>,
    _query: Query<PageQuery>,
) -> ApiResult<Json<Page<Workflow>>> {
    Err(ApiError::not_implemented())
}

/// Describe the form that starts a workflow.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/form",
    params(WorkflowPath, WorkflowFormQuery),
    responses((status = 200, body = WorkflowForm))
)]
pub async fn get_workflow_form(
    _path: Path<WorkflowPath>,
    _query: Query<WorkflowFormQuery>,
) -> ApiResult<Json<WorkflowForm>> {
    Err(ApiError::not_implemented())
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
    _path: Path<WorkflowPath>,
    _body: extract::Json<DispatchBody>,
) -> ApiResult<Json<Dispatched>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/enable",
    params(WorkflowPath),
    responses((status = 204))
)]
pub async fn enable_workflow(_path: Path<WorkflowPath>) -> ApiResult<StatusCode> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/workflows/{workflowId}/disable",
    params(WorkflowPath),
    responses((status = 204))
)]
pub async fn disable_workflow(_path: Path<WorkflowPath>) -> ApiResult<StatusCode> {
    Err(ApiError::not_implemented())
}
