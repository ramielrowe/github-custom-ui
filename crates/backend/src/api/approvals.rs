//! Approvals are a preview. Both styles have to work before this part is frozen, so it can still
//! change after version 1 of the rest.
//!
//! Pages should follow the permissions and flags here, and not decide by `style`.

use super::common::{FullName, Link, Page, Permission, Person, RepoRef, Sha};
use crate::{
    error::{ApiError, ApiResult},
    extract::{self, Path, Query},
    sessions::SignedIn,
};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStyle {
    /// This app records the approval and starts the workflow. The deploy job checks it.
    AppRun,
    /// A pull request into a release branch, which GitHub protects.
    PullRequest,
}

/// How deployments to one environment get approved.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPolicy {
    pub style: ApprovalStyle,
    /// Slugs of the GitHub teams whose members can approve.
    pub approver_teams: Vec<String>,
    pub allow_self_approval: bool,
    pub can_request: Permission,
    /// Whether a request can name an earlier commit, for example to roll back.
    pub can_choose_commit: bool,
    /// Ways in which deployments could avoid the approval, written for people.
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Requested,
    /// Approved, but the deployment has not started yet.
    Approved,
    Rejected,
    /// Withdrawn before the deployment started.
    Cancelled,
    Deploying,
    /// The deployment ended. `outcome` says how.
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Success,
    Failure,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approved,
    Rejected,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ApprovalDecision {
    pub verdict: Verdict,
    pub by: Option<Person>,
    pub at: DateTime<Utc>,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    /// Its form depends on the style, so treat it as plain text.
    pub id: String,
    pub repo: RepoRef,
    pub environment: String,
    pub style: ApprovalStyle,
    pub sha: Sha,
    pub state: ApprovalState,
    /// Null until `state` is `done`.
    pub outcome: Option<ApprovalOutcome>,
    pub comment: Option<String>,
    pub requested_by: Option<Person>,
    pub requested_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decisions: Vec<ApprovalDecision>,
    /// The deployment's run, once it started.
    pub run: Option<ApprovalRun>,
    /// Set only for the pull request style.
    pub pull_request: Option<ApprovalPullRequest>,
    pub can_approve: Permission,
    pub can_reject: Permission,
    pub can_cancel: Permission,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ApprovalRun {
    pub id: u64,
    pub url: Link,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ApprovalPullRequest {
    pub number: u64,
    pub url: Link,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPath {
    pub approval_id: String,
}

/// Covers every repo that this person can see, unless `repo` narrows it.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalQuery {
    pub cursor: Option<String>,
    /// Repeat it for several repos.
    #[serde(default)]
    #[param(required = false)]
    pub repo: Vec<FullName>,
    pub environment: Option<String>,
    /// Repeat it for several states.
    #[serde(default)]
    #[param(required = false)]
    pub state: Vec<ApprovalState>,
    /// Only the ones that this person can approve now.
    #[serde(default)]
    #[param(required = false)]
    pub can_approve: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestApprovalBody {
    pub environment: String,
    /// The commit to deploy. Leave it out for the newest one on the default branch.
    pub sha: Option<Sha>,
    pub comment: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DecideApprovalBody {
    /// The commit that the person was looking at. If the request has moved on, the answer is `conflict`.
    pub sha: Sha,
    pub comment: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelApprovalBody {
    pub comment: Option<String>,
}

/// List approvals across repos, newest first.
#[utoipa::path(get, path = "/approvals", params(ApprovalQuery), responses((status = 200, body = Page<Approval>)))]
pub async fn list_approvals(
    _person: SignedIn,
    _query: Query<ApprovalQuery>,
) -> ApiResult<Json<Page<Approval>>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(get, path = "/approvals/{approvalId}", params(ApprovalPath), responses((status = 200, body = Approval)))]
pub async fn get_approval(
    _person: SignedIn,
    _path: Path<ApprovalPath>,
) -> ApiResult<Json<Approval>> {
    Err(ApiError::not_implemented())
}

/// Ask for a deployment.
#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/approvals",
    params(RepoRef),
    request_body = RequestApprovalBody,
    responses((status = 200, body = Approval))
)]
pub async fn request_approval(
    _person: SignedIn,
    _path: Path<RepoRef>,
    _body: extract::Json<RequestApprovalBody>,
) -> ApiResult<Json<Approval>> {
    Err(ApiError::not_implemented())
}

/// Approve a request, which starts the deployment.
#[utoipa::path(
    post,
    path = "/approvals/{approvalId}/approve",
    params(ApprovalPath),
    request_body = DecideApprovalBody,
    responses((status = 200, body = Approval))
)]
pub async fn approve(
    _person: SignedIn,
    _path: Path<ApprovalPath>,
    _body: extract::Json<DecideApprovalBody>,
) -> ApiResult<Json<Approval>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    post,
    path = "/approvals/{approvalId}/reject",
    params(ApprovalPath),
    request_body = DecideApprovalBody,
    responses((status = 200, body = Approval))
)]
pub async fn reject(
    _person: SignedIn,
    _path: Path<ApprovalPath>,
    _body: extract::Json<DecideApprovalBody>,
) -> ApiResult<Json<Approval>> {
    Err(ApiError::not_implemented())
}

/// Withdraw a request.
#[utoipa::path(
    post,
    path = "/approvals/{approvalId}/cancel",
    params(ApprovalPath),
    request_body = CancelApprovalBody,
    responses((status = 200, body = Approval))
)]
pub async fn cancel_approval(
    _person: SignedIn,
    _path: Path<ApprovalPath>,
    _body: extract::Json<CancelApprovalBody>,
) -> ApiResult<Json<Approval>> {
    Err(ApiError::not_implemented())
}
