use super::{
    common::{Link, Name, Page, PageQuery, Person, RepoRef, Sha},
    repo_api::RepoApi,
    repos::{Access, read_repo},
    session::ActionName,
};
use crate::{
    audit,
    error::{ApiError, ApiResult, ErrorCode},
    extract::{self, Path, Query},
    sessions::{Account, SignedIn},
};
use axum::{Json, http::StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    /// The job has not ended, or GitHub is still saving its log.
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
    /// Leaves out runs that wait for another run to end, because GitHub lists those apart.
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

/// The most of a log that the browser gets.
const LONGEST_LOG: usize = 2 * 1024 * 1024;

/// GitHub needs a moment to save the log of a job that has just ended.
const LOG_DELAY: TimeDelta = TimeDelta::minutes(5);

impl RunState {
    fn from_github(status: &str) -> Self {
        match status {
            "queued" | "requested" | "pending" => Self::Queued,
            "waiting" => Self::Waiting,
            "in_progress" => Self::Running,
            "completed" => Self::Completed,
            _ => Self::Unknown,
        }
    }
}

impl Conclusion {
    fn from_github(conclusion: &str) -> Self {
        match conclusion {
            "success" => Self::Success,
            "failure" => Self::Failure,
            "cancelled" => Self::Cancelled,
            "skipped" => Self::Skipped,
            "timed_out" => Self::TimedOut,
            "neutral" => Self::Neutral,
            "stale" => Self::Stale,
            "action_required" => Self::ActionRequired,
            "startup_failure" => Self::StartupFailure,
            _ => Self::Unknown,
        }
    }
}

impl RunFilter {
    fn for_github(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Waiting => "waiting",
            Self::Running => "in_progress",
            Self::Completed => "completed",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::TimedOut => "timed_out",
            Self::Neutral => "neutral",
            Self::Stale => "stale",
            Self::ActionRequired => "action_required",
            Self::StartupFailure => "startup_failure",
        }
    }
}

/// How far something is, in GitHub's words. Runs, jobs and steps all have this.
#[derive(Deserialize)]
struct Progress {
    status: Option<String>,
    conclusion: Option<String>,
}

impl Progress {
    fn convert(&self) -> (RunState, Option<Conclusion>) {
        let state = self.status.as_deref().map_or(RunState::Unknown, RunState::from_github);
        let conclusion = self.conclusion.as_deref().filter(|_| state == RunState::Completed);
        (state, conclusion.map(Conclusion::from_github))
    }
}

#[derive(Deserialize)]
struct GitHubRun {
    id: u64,
    workflow_id: u64,
    name: Option<String>,
    path: String,
    display_title: String,
    run_number: u64,
    run_attempt: Option<u64>,
    event: String,
    head_branch: Option<String>,
    head_sha: Sha,
    #[serde(flatten)]
    progress: Progress,
    created_at: DateTime<Utc>,
    run_started_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
    actor: Option<Account>,
    triggering_actor: Option<Account>,
    html_url: String,
}

impl GitHubRun {
    fn convert(self, repo: &RepoRef) -> Option<Run> {
        let (state, conclusion) = self.progress.convert();
        Some(Run {
            id: self.id,
            repo: repo.clone(),
            workflow_id: self.workflow_id,
            workflow_name: self.name.unwrap_or(self.path),
            title: self.display_title,
            number: self.run_number,
            attempt: self.run_attempt.unwrap_or(1),
            event: self.event,
            branch: self.head_branch,
            sha: self.head_sha,
            state,
            conclusion,
            created_at: self.created_at,
            started_at: self.run_started_at,
            // GitHub has no time for the end. A run does not change after it, apart from being deleted.
            completed_at: (state == RunState::Completed).then_some(self.updated_at),
            started_by: Person::from_github(self.actor),
            attempt_started_by: Person::from_github(self.triggering_actor),
            url: Link::new(&self.html_url)?,
        })
    }
}

#[derive(Deserialize)]
struct GitHubJob {
    id: u64,
    run_id: u64,
    run_attempt: Option<u64>,
    name: String,
    #[serde(flatten)]
    progress: Progress,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    steps: Vec<GitHubStep>,
    runner_name: Option<String>,
    html_url: Option<String>,
}

#[derive(Deserialize)]
struct GitHubStep {
    number: u64,
    name: String,
    #[serde(flatten)]
    progress: Progress,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
}

impl GitHubJob {
    fn convert(self, repo: &RepoRef) -> Option<Job> {
        let (state, conclusion) = self.progress.convert();
        // GitHub gives a waiting job the time at which it was created.
        let started = !matches!(state, RunState::Queued | RunState::Waiting);
        Some(Job {
            id: self.id,
            repo: repo.clone(),
            run_id: self.run_id,
            attempt: self.run_attempt.unwrap_or(1),
            name: self.name,
            state,
            conclusion,
            started_at: self.started_at.filter(|_| started),
            completed_at: self.completed_at,
            steps: self.steps.into_iter().map(GitHubStep::convert).collect(),
            runner_name: self.runner_name.filter(|name| !name.is_empty()),
            url: Link::new(&self.html_url?)?,
        })
    }
}

impl GitHubStep {
    fn convert(self) -> Step {
        let (state, conclusion) = self.progress.convert();
        Step {
            number: self.number,
            name: self.name,
            state,
            conclusion,
            started_at: self.started_at,
            completed_at: self.completed_at,
        }
    }
}

/// List runs, newest first.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs",
    params(RepoRef, RunQuery),
    responses((status = 200, body = Page<Run>))
)]
pub async fn list_runs(
    person: SignedIn,
    Path(path): Path<RepoRef>,
    Query(input): Query<RunQuery>,
) -> ApiResult<Json<Page<Run>>> {
    #[derive(Deserialize)]
    struct Runs {
        workflow_runs: Vec<GitHubRun>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let list = match input.workflow_id {
        Some(id) => format!("/actions/workflows/{id}/runs"),
        None => "/actions/runs".into(),
    };
    let filters = [
        ("branch", input.branch.as_deref()),
        ("event", input.event.as_deref()),
        ("actor", input.started_by.as_deref()),
        ("status", input.status.map(RunFilter::for_github)),
    ];
    let convert = |list: Runs| {
        list.workflow_runs.into_iter().filter_map(|run| run.convert(&api.repo)).collect()
    };
    Ok(Json(api.list(&list, &filters, 30, input.cursor.as_deref(), convert).await?))
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}",
    params(RunPath, AttemptQuery),
    responses((status = 200, body = Run))
)]
pub async fn get_run(
    person: SignedIn,
    Path(path): Path<RunPath>,
    Query(input): Query<AttemptQuery>,
) -> ApiResult<Json<Run>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let attempt = input.attempt.map_or(String::new(), |number| format!("/attempts/{number}"));
    let run: GitHubRun = api.get(&format!("/actions/runs/{}{attempt}", path.run_id)).await?;
    let run = run.convert(&api.repo);
    Ok(Json(run.ok_or_else(|| ApiError::internal("a run's address is not a link"))?))
}

/// List the jobs of one attempt.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/jobs",
    params(RunPath, JobQuery),
    responses((status = 200, body = Page<Job>))
)]
pub async fn list_jobs(
    person: SignedIn,
    Path(path): Path<RunPath>,
    Query(input): Query<JobQuery>,
) -> ApiResult<Json<Page<Job>>> {
    #[derive(Deserialize)]
    struct Jobs {
        jobs: Vec<GitHubJob>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let attempt = input.attempt.map_or(String::new(), |number| format!("/attempts/{number}"));
    let list = format!("/actions/runs/{}{attempt}/jobs", path.run_id);
    let convert =
        |list: Jobs| list.jobs.into_iter().filter_map(|job| job.convert(&api.repo)).collect();
    Ok(Json(api.list(&list, &[], 100, input.cursor.as_deref(), convert).await?))
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/artifacts",
    params(RunPath, PageQuery),
    responses((status = 200, body = Page<Artifact>))
)]
pub async fn list_artifacts(
    person: SignedIn,
    Path(path): Path<RunPath>,
    Query(input): Query<PageQuery>,
) -> ApiResult<Json<Page<Artifact>>> {
    #[derive(Deserialize)]
    struct GitHubArtifact {
        id: u64,
        name: String,
        size_in_bytes: u64,
        created_at: Option<DateTime<Utc>>,
        expires_at: Option<DateTime<Utc>>,
        expired: bool,
    }
    #[derive(Deserialize)]
    struct Artifacts {
        artifacts: Vec<GitHubArtifact>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let web = &api.person.state.github.urls.web;
    let run = format!("{web}/{}/actions/runs/{}", api.repo.full_name(), path.run_id);
    let convert = |list: Artifacts| {
        let artifacts = list.artifacts.into_iter();
        artifacts
            .filter_map(|artifact| {
                Some(Artifact {
                    id: artifact.id,
                    name: artifact.name,
                    size_bytes: artifact.size_in_bytes,
                    created_at: artifact.created_at,
                    expires_at: artifact.expires_at,
                    expired: artifact.expired,
                    // The API's own address needs a token, and this one works in the browser.
                    url: Link::new(&format!("{run}/artifacts/{}", artifact.id))?,
                })
            })
            .collect()
    };
    let list = format!("/actions/runs/{}/artifacts", path.run_id);
    Ok(Json(api.list(&list, &[], 100, input.cursor.as_deref(), convert).await?))
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/jobs/{jobId}/log",
    params(JobPath),
    responses((status = 200, body = JobLog))
)]
pub async fn get_job_log(person: SignedIn, Path(path): Path<JobPath>) -> ApiResult<Json<JobLog>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let job: GitHubJob = api.get(&format!("/actions/jobs/{}", path.job_id)).await?;
    let (state, conclusion) = job.progress.convert();
    if state != RunState::Completed {
        return Ok(Json(JobLog::NotFinished));
    }
    if conclusion == Some(Conclusion::Skipped) || job.steps.is_empty() {
        return Ok(Json(JobLog::NeverRan));
    }
    // Taken before GitHub gives the address, because that works only for a minute.
    let _permit = api.person.state.limits.download(api.person.person.id).await;
    let end = match api.location(&format!("/actions/jobs/{}/logs", path.job_id)).await {
        Ok(address) => api.person.state.github.download_end(&address, LONGEST_LOG).await?,
        Err(error) if error.code == ErrorCode::NotFound => None,
        Err(error) => return Err(error),
    };
    let Some(end) = end else {
        let recent = job.completed_at.is_some_and(|at| Utc::now() - at < LOG_DELAY);
        return Ok(Json(if recent { JobLog::NotFinished } else { JobLog::Expired }));
    };
    let text = String::from_utf8_lossy(&end.bytes);
    let text = if end.truncated {
        // The first line is probably not whole.
        text.split_once('\n').map_or(&*text, |(_, rest)| rest)
    } else {
        text.trim_start_matches('\u{feff}')
    };
    Ok(Json(JobLog::Available { text: text.to_owned(), truncated: end.truncated }))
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
    person: SignedIn,
    Path(path): Path<RunPath>,
    extract::Json(body): extract::Json<RerunBody>,
) -> ApiResult<StatusCode> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let run_id = path.run_id;
    let (address, job_id, details) = match body {
        RerunBody::All {} => (
            format!("/actions/runs/{run_id}/rerun"),
            None,
            json!({ "runId": run_id, "jobs": "all" }),
        ),
        RerunBody::Failed {} => (
            format!("/actions/runs/{run_id}/rerun-failed-jobs"),
            None,
            json!({ "runId": run_id, "jobs": "failed" }),
        ),
        RerunBody::One { job_id } => (
            format!("/actions/jobs/{job_id}/rerun"),
            Some(job_id),
            json!({ "runId": run_id, "jobs": "one", "jobId": job_id }),
        ),
    };
    let repo = api.clone();
    let work = async move {
        if let Some(job_id) = job_id {
            // GitHub looks only at the job, so the run that we record has to be the right one.
            let job: GitHubJob = api.get(&format!("/actions/jobs/{job_id}")).await?;
            if job.run_id != run_id {
                let message = "This run has no such job";
                return Err(ApiError::new(ErrorCode::NotFound, message));
            }
        }
        match api.send(Method::POST, &address, None).await {
            // GitHub gives this for a run that is still going too.
            Err(error) if error.code == ErrorCode::Forbidden => {
                let run = api.get::<GitHubRun>(&format!("/actions/runs/{run_id}")).await;
                let access = read_repo(&api).await.map(|repo| repo.access);
                let going = run.is_ok_and(|run| run.progress.convert().0 != RunState::Completed);
                if going && access.is_ok_and(|access| access >= Access::Write) {
                    let message = "This run has not ended yet";
                    return Err(ApiError::new(ErrorCode::Conflict, message));
                }
                Err(error)
            }
            answer => answer.map(drop),
        }
    };
    audit::change(&repo, ActionName::RunRerun, details, work).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/repos/{owner}/{name}/runs/{runId}/cancel",
    params(RunPath),
    request_body = CancelRunBody,
    responses((status = 204))
)]
pub async fn cancel_run(
    person: SignedIn,
    Path(path): Path<RunPath>,
    extract::Json(body): extract::Json<CancelRunBody>,
) -> ApiResult<StatusCode> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let how = if body.force { "force-cancel" } else { "cancel" };
    let address = format!("/actions/runs/{}/{how}", path.run_id);
    let details = json!({ "runId": path.run_id, "force": body.force });
    change(api, ActionName::RunCancel, details, Method::POST, address).await
}

/// Makes a change for which GitHub needs no body and gives no data.
pub async fn change(
    api: RepoApi,
    action: ActionName,
    details: Value,
    method: Method,
    address: String,
) -> ApiResult<StatusCode> {
    let repo = api.clone();
    let work = async move { api.send(method, &address, None).await.map(drop) };
    audit::change(&repo, action, details, work).await?;
    Ok(StatusCode::NO_CONTENT)
}
