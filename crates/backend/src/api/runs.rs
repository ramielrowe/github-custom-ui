use super::common::{Link, Name, Page, PageQuery, Person, RepoRef, Sha};
use crate::{
    error::{ApiError, ApiResult},
    extract::{self, Path, Query},
};
use axum::{Json, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// GitHub has more states than this. `queued` also covers GitHub's `requested` and `pending`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    /// A protection rule on GitHub is holding the run.
    Waiting,
    Running,
    Completed,
    /// GitHub sent a value that this version does not know.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    Neutral,
    Stale,
    ActionRequired,
    StartupFailure,
    /// GitHub sent a value that this version does not know.
    Unknown,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: u64,
    pub repo: RepoRef,
    pub workflow_id: u64,
    pub workflow_name: String,
    pub title: String,
    /// Counts up within the workflow.
    pub number: u64,
    pub attempt: u64,
    pub event: String,
    pub branch: Option<String>,
    pub sha: Sha,
    pub state: RunState,
    /// Null until `state` is `completed`.
    pub conclusion: Option<Conclusion>,
    pub created_at: DateTime<Utc>,
    /// When this attempt started.
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    /// Null when the account was deleted.
    pub started_by: Option<Person>,
    /// Differs from `startedBy` after someone else re-runs it.
    pub attempt_started_by: Option<Person>,
    pub url: Link,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u64,
    pub repo: RepoRef,
    pub run_id: u64,
    pub attempt: u64,
    pub name: String,
    pub state: RunState,
    pub conclusion: Option<Conclusion>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub steps: Vec<Step>,
    pub runner_name: Option<String>,
    pub url: Link,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub number: u64,
    pub name: String,
    pub state: RunState,
    pub conclusion: Option<Conclusion>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// GitHub gives out a job's log only after the job ends.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JobLog {
    NotFinished,
    /// The job ended without running, for example because it was skipped.
    NeverRan,
    Expired,
    Available {
        text: String,
        /// True when the log was too large and only its end is included.
        truncated: bool,
    },
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub created_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub expired: bool,
    /// Downloads the artifact from GitHub.
    pub url: Link,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct RunPath {
    pub owner: Name,
    pub name: Name,
    pub run_id: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct JobPath {
    pub owner: Name,
    pub name: Name,
    pub job_id: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunQuery {
    pub cursor: Option<String>,
    pub workflow_id: Option<u64>,
    pub branch: Option<String>,
    pub event: Option<String>,
    /// A login.
    pub started_by: Option<String>,
    #[param(inline)]
    pub status: Option<RunFilter>,
}

/// A state, or a conclusion of completed runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunFilter {
    Queued,
    Waiting,
    Running,
    Completed,
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    Neutral,
    Stale,
    ActionRequired,
    StartupFailure,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct AttemptQuery {
    /// Leave it out for the latest attempt.
    pub attempt: Option<u64>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct JobQuery {
    pub cursor: Option<String>,
    /// Leave it out for the latest attempt.
    pub attempt: Option<u64>,
}

#[derive(Debug, PartialEq, Deserialize, ToSchema)]
#[serde(tag = "jobs", rename_all = "snake_case", deny_unknown_fields)]
pub enum RerunBody {
    // Written with braces, because serde does not refuse unknown fields otherwise.
    All {},
    Failed {},
    #[serde(rename_all = "camelCase")]
    One {
        job_id: u64,
    },
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelRunBody {
    /// Stops a run that ignores a normal cancel.
    #[serde(default)]
    pub force: bool,
}

/// List runs, newest first.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs",
    params(RepoRef, RunQuery),
    responses((status = 200, body = Page<Run>))
)]
pub async fn list_runs(
    _path: Path<RepoRef>,
    _query: Query<RunQuery>,
) -> ApiResult<Json<Page<Run>>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}",
    params(RunPath, AttemptQuery),
    responses((status = 200, body = Run))
)]
pub async fn get_run(_path: Path<RunPath>, _query: Query<AttemptQuery>) -> ApiResult<Json<Run>> {
    Err(ApiError::not_implemented())
}

/// List the jobs of one attempt.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/jobs",
    params(RunPath, JobQuery),
    responses((status = 200, body = Page<Job>))
)]
pub async fn list_jobs(
    _path: Path<RunPath>,
    _query: Query<JobQuery>,
) -> ApiResult<Json<Page<Job>>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/artifacts",
    params(RunPath, PageQuery),
    responses((status = 200, body = Page<Artifact>))
)]
pub async fn list_artifacts(
    _path: Path<RunPath>,
    _query: Query<PageQuery>,
) -> ApiResult<Json<Page<Artifact>>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/jobs/{jobId}/log",
    params(JobPath),
    responses((status = 200, body = JobLog))
)]
pub async fn get_job_log(_path: Path<JobPath>) -> ApiResult<Json<JobLog>> {
    Err(ApiError::not_implemented())
}

/// Run a finished run again, as a new attempt.
#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/runs/{runId}/rerun",
    params(RunPath),
    request_body = RerunBody,
    responses((status = 204))
)]
pub async fn rerun_run(
    _path: Path<RunPath>,
    _body: extract::Json<RerunBody>,
) -> ApiResult<StatusCode> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/runs/{runId}/cancel",
    params(RunPath),
    request_body = CancelRunBody,
    responses((status = 204))
)]
pub async fn cancel_run(
    _path: Path<RunPath>,
    _body: extract::Json<CancelRunBody>,
) -> ApiResult<StatusCode> {
    Err(ApiError::not_implemented())
}
