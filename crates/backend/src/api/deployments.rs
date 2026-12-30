use super::{
    approvals::ApprovalPolicy,
    common::{Link, Page, PageQuery, Person, RepoRef, Sha},
};
use crate::{
    error::{ApiError, ApiResult},
    extract::{Path, Query},
};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentState {
    Pending,
    Running,
    Success,
    Failure,
    /// A later deployment replaced it.
    Inactive,
    /// GitHub sent a value that this version does not know.
    Unknown,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Deployment {
    pub id: u64,
    pub repo: RepoRef,
    pub environment: String,
    pub r#ref: String,
    pub sha: Sha,
    pub description: Option<String>,
    pub state: DeploymentState,
    pub created_by: Option<Person>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The run that made it, when a workflow did.
    pub run_id: Option<u64>,
    /// The deployed site.
    pub environment_url: Option<Link>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub repo: RepoRef,
    pub name: String,
    pub latest_deployment: Option<Deployment>,
    /// Null when deployments here need no approval in this app. A preview, like the rest of approvals.
    pub approval: Option<ApprovalPolicy>,
    pub url: Link,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeploymentQuery {
    pub cursor: Option<String>,
    pub environment: Option<String>,
    pub sha: Option<Sha>,
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/environments",
    params(RepoRef, PageQuery),
    responses((status = 200, body = Page<Environment>))
)]
pub async fn list_environments(
    _path: Path<RepoRef>,
    _query: Query<PageQuery>,
) -> ApiResult<Json<Page<Environment>>> {
    Err(ApiError::not_implemented())
}

/// List deployments, newest first.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/deployments",
    params(RepoRef, DeploymentQuery),
    responses((status = 200, body = Page<Deployment>))
)]
pub async fn list_deployments(
    _path: Path<RepoRef>,
    _query: Query<DeploymentQuery>,
) -> ApiResult<Json<Page<Deployment>>> {
    Err(ApiError::not_implemented())
}
