use super::{Answer, Failure, PageQuery, access::Caller, counted, only};
use crate::{
    Simulator,
    state::{Artifact, Attempt, Conclusion, Job, Repo, Run, State as GitHub, Status, Workflow},
    workflow_file::WorkflowFile,
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use chrono::TimeDelta;
use serde::Deserialize;
use serde_json::{Map, Value, json};

type RepoPath = Path<(String, String)>;
type ItemPath<T = u64> = Path<(String, String, T)>;

pub fn router() -> Router<Simulator> {
    let api = Router::new()
        .route("/workflows", get(list_workflows))
        .route("/workflows/{workflow}", get(get_workflow))
        .route("/workflows/{workflow}/enable", put(enable_workflow))
        .route("/workflows/{workflow}/disable", put(disable_workflow))
        .route("/workflows/{workflow}/dispatches", post(dispatch))
        .route("/workflows/{workflow}/runs", get(list_workflow_runs))
        .route("/runs", get(list_runs))
        .route("/runs/{run}", get(get_run))
        .route("/runs/{run}/attempts/{attempt}", get(get_attempt))
        .route("/runs/{run}/attempts/{attempt}/jobs", get(list_attempt_jobs))
        .route("/runs/{run}/jobs", get(list_jobs))
        .route("/runs/{run}/artifacts", get(list_artifacts))
        .route("/artifacts/{artifact}", get(get_artifact))
        .route("/artifacts/{artifact}/zip", get(download_artifact))
        .route("/runs/{run}/rerun", post(rerun))
        .route("/runs/{run}/rerun-failed-jobs", post(rerun_failed))
        .route("/runs/{run}/cancel", post(cancel))
        .route("/runs/{run}/force-cancel", post(force_cancel))
        .route("/jobs/{job}", get(get_job))
        .route("/jobs/{job}/logs", get(get_log))
        .route("/jobs/{job}/rerun", post(rerun_job));
    Router::new().nest("/repos/{owner}/{repo}/actions", api)
}

/// GitHub accepts an ID or a file name.
fn find_workflow<'a>(repo: &'a Repo, key: &str) -> Answer<&'a Workflow> {
    let matches = |workflow: &&Workflow| {
        workflow.id.to_string() == key || workflow.path.rsplit('/').next() == Some(key)
    };
    repo.workflows.values().find(matches).ok_or_else(Failure::not_found)
}

fn find_run<'a>(state: &'a GitHub, repo: &Repo, id: u64) -> Answer<&'a Run> {
    state.runs.get(&id).filter(|run| run.repo == repo.name).ok_or_else(Failure::not_found)
}

fn find_job<'a>(
    state: &'a GitHub,
    repo: &Repo,
    id: u64,
) -> Answer<(&'a Run, &'a Attempt, &'a Job)> {
    state
        .runs
        .values()
        .filter(|run| run.repo == repo.name)
        .flat_map(|run| run.attempts.iter().map(move |attempt| (run, attempt)))
        .find_map(|(run, attempt)| {
            attempt.jobs.iter().find(|job| job.id == id).map(|job| (run, attempt, job))
        })
        .ok_or_else(Failure::not_found)
}

async fn list_workflows(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): RepoPath,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let items =
            repo.workflows.values().map(|workflow| state.workflow_json(repo, workflow)).collect();
        Ok(counted(&page, &state.urls.api, &uri, "workflows", items))
    })
}

async fn get_workflow(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, workflow)): ItemPath<String>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        Ok(Json(state.workflow_json(repo, find_workflow(repo, &workflow)?)))
    })
}

async fn enable_workflow(
    simulator: State<Simulator>,
    caller: Caller,
    path: ItemPath<String>,
) -> Answer<StatusCode> {
    set_enabled(simulator, caller, path, true)
}

async fn disable_workflow(
    simulator: State<Simulator>,
    caller: Caller,
    path: ItemPath<String>,
) -> Answer<StatusCode> {
    set_enabled(simulator, caller, path, false)
}

fn set_enabled(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, workflow)): ItemPath<String>,
    enabled: bool,
) -> Answer<StatusCode> {
    simulator.with(|state| {
        let repo = caller.write(state, (&owner, &name), "actions")?;
        let (name, path) = (repo.name.clone(), find_workflow(repo, &workflow)?.path.clone());
        state.repo_mut(&name).workflows.get_mut(&path).expect("it was just found").enabled =
            enabled;
        Ok(StatusCode::NO_CONTENT)
    })
}

#[derive(Deserialize)]
struct Dispatch {
    r#ref: String,
    #[serde(default)]
    inputs: Map<String, Value>,
    #[serde(default)]
    return_run_details: bool,
}

async fn dispatch(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, workflow)): ItemPath<String>,
    headers: HeaderMap,
    Json(input): Json<Dispatch>,
) -> Answer<Response> {
    simulator.with(|state| {
        let repo = caller.write(state, (&owner, &name), "actions")?;
        let workflow = find_workflow(repo, &workflow)?;
        if !workflow.enabled {
            return Err(Failure::unprocessable(
                "Cannot trigger a 'workflow_dispatch' on a disabled workflow",
            ));
        }
        let branch = input.r#ref.strip_prefix("refs/heads/").unwrap_or(&input.r#ref);
        // Unlike other places, a dispatch does not accept a SHA.
        let commit = repo.branches.get(branch).map(|sha| repo.commits[sha].clone());
        let commit = commit
            .ok_or_else(|| Failure::unprocessable(format!("No ref found for: {}", input.r#ref)))?;
        let (name, path) = (repo.name.clone(), workflow.path.clone());
        let file = commit.files.get(&path).map(|text| WorkflowFile::parse(&path, text));
        let file = file.ok_or_else(Failure::not_found)?;
        if let Some(problem) = file.dispatch_problem(&input.inputs) {
            return Err(Failure::unprocessable(problem));
        }
        let user = caller.user(state).clone();
        let id = state.create_run(&name, &path, &file, branch, &commit, &user, "workflow_dispatch");
        // API version 2026-03-10 always gives the run, and older ones only on request.
        let newer =
            headers.get("x-github-api-version").is_some_and(|version| version == "2026-03-10");
        if !newer && !input.return_run_details {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let run = state.run_json(state.run(id), state.run(id).latest());
        let details =
            json!({ "workflow_run_id": id, "run_url": run["url"], "html_url": run["html_url"] });
        Ok(Json(details).into_response())
    })
}

#[derive(Deserialize)]
struct RunQuery {
    actor: Option<String>,
    branch: Option<String>,
    event: Option<String>,
    head_sha: Option<String>,
    /// A status or a conclusion.
    status: Option<String>,
}

impl RunQuery {
    fn matches(&self, run: &Run) -> bool {
        let same = |wanted: &Option<String>, actual: &str| {
            wanted.as_deref().is_none_or(|wanted| wanted == actual)
        };
        let latest = run.latest();
        let status = self.status.as_ref().is_none_or(|wanted| {
            json!(latest.status) == *wanted || json!(latest.conclusion) == *wanted
        });
        status
            && same(&self.actor, &run.started_by.login)
            && same(&self.branch, &run.branch)
            && same(&self.event, &run.event)
            && same(&self.head_sha, &run.sha)
    }
}

async fn list_runs(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): RepoPath,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
    Query(query): Query<RunQuery>,
) -> Answer<Response> {
    only(&uri, &["actor", "branch", "event", "head_sha", "status"])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        // Newest first.
        let runs =
            state.runs.values().rev().filter(|run| run.repo == repo.name && query.matches(run));
        let items = runs.map(|run| state.run_json(run, run.latest())).collect();
        Ok(counted(&page, &state.urls.api, &uri, "workflow_runs", items))
    })
}

async fn list_workflow_runs(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, workflow)): ItemPath<String>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
    Query(query): Query<RunQuery>,
) -> Answer<Response> {
    only(&uri, &["actor", "branch", "event", "head_sha", "status"])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let workflow = find_workflow(repo, &workflow)?.id;
        let runs = state
            .runs
            .values()
            .rev()
            .filter(|run| run.workflow.id == workflow && query.matches(run));
        let items = runs.map(|run| state.run_json(run, run.latest())).collect();
        Ok(counted(&page, &state.urls.api, &uri, "workflow_runs", items))
    })
}

async fn get_run(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let run = find_run(state, repo, id)?;
        Ok(Json(state.run_json(run, run.latest())))
    })
}

fn find_attempt(run: &Run, number: u64) -> Answer<&Attempt> {
    run.attempts.iter().find(|attempt| attempt.number == number).ok_or_else(Failure::not_found)
}

async fn get_attempt(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id, number)): Path<(String, String, u64, u64)>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let run = find_run(state, repo, id)?;
        Ok(Json(state.run_json(run, find_attempt(run, number)?)))
    })
}

async fn list_attempt_jobs(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id, number)): Path<(String, String, u64, u64)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let run = find_run(state, repo, id)?;
        let attempt = find_attempt(run, number)?;
        let items = attempt.jobs.iter().map(|job| state.job_json(run, attempt, job)).collect();
        Ok(counted(&page, &state.urls.api, &uri, "jobs", items))
    })
}

#[derive(Deserialize)]
struct JobsQuery {
    filter: Option<String>,
}

async fn list_jobs(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
    Query(query): Query<JobsQuery>,
) -> Answer<Response> {
    only(&uri, &["filter"])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let run = find_run(state, repo, id)?;
        let all = query.filter.as_deref() == Some("all");
        let attempts = if all { &run.attempts[..] } else { std::slice::from_ref(run.latest()) };
        let jobs =
            attempts.iter().flat_map(|attempt| attempt.jobs.iter().map(move |job| (attempt, job)));
        let items = jobs.map(|(attempt, job)| state.job_json(run, attempt, job)).collect();
        Ok(counted(&page, &state.urls.api, &uri, "jobs", items))
    })
}

#[derive(Deserialize)]
struct ArtifactsQuery {
    name: Option<String>,
}

async fn list_artifacts(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
    Query(query): Query<ArtifactsQuery>,
) -> Answer<Response> {
    only(&uri, &["name"])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        find_run(state, repo, id)?;
        let named = |name: &str| query.name.as_ref().is_none_or(|wanted| name == wanted);
        let artifacts = repo.artifacts.iter().rev();
        let artifacts = artifacts.filter(|each| each.run_id == id && named(&each.name));
        let items = artifacts.map(|artifact| state.artifact_json(repo, artifact)).collect();
        Ok(counted(&page, &state.urls.api, &uri, "artifacts", items))
    })
}

fn find_artifact(repo: &Repo, id: u64) -> Answer<&Artifact> {
    repo.artifacts.iter().find(|artifact| artifact.id == id).ok_or_else(Failure::not_found)
}

async fn get_artifact(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        Ok(Json(state.artifact_json(repo, find_artifact(repo, id)?)))
    })
}

/// Sends the client on to the artifact's own address, which works without a token.
async fn download_artifact(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer<Response> {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        if find_artifact(repo, id)?.expires_at() <= state.now() {
            return Err(Failure::new(StatusCode::GONE, "Artifact has expired"));
        }
        // The documentation says one minute. The real addresses said ten.
        let expires = (state.now() + TimeDelta::minutes(1)).timestamp();
        let location = format!("{}/{id}?expires={expires}", state.urls.artifacts);
        Ok((StatusCode::FOUND, Redirect::to(&location)).into_response())
    })
}

async fn get_job(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let (run, attempt, job) = find_job(state, repo, id)?;
        Ok(Json(state.job_json(run, attempt, job)))
    })
}

/// Sends the client on to the log's own address, which works without a token.
async fn get_log(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer<Response> {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let (_, _, job) = find_job(state, repo, id)?;
        // Developers report this for a job that is still running. The live test has not confirmed it.
        if job.status != Status::Completed || job.log_deleted {
            return Err(Failure::not_found());
        }
        let expires = (state.now() + TimeDelta::minutes(1)).timestamp();
        let location = format!("{}/{id}?expires={expires}", state.urls.logs);
        // GitHub uses 302.
        Ok((StatusCode::FOUND, Redirect::to(&location)).into_response())
    })
}

async fn rerun(simulator: State<Simulator>, caller: Caller, path: ItemPath) -> Answer<StatusCode> {
    let run = path.0.2;
    let answer = start_attempt(simulator.clone(), caller, path, |jobs| (0..jobs.len()).collect())?;
    // Seen on the real GitHub. It was not tried for a new attempt of only some jobs.
    simulator.with(|state| {
        let repo = state.run(run).repo.clone();
        state.repo_mut(&repo).artifacts.retain(|artifact| artifact.run_id != run);
    });
    Ok(answer)
}

async fn rerun_failed(
    simulator: State<Simulator>,
    caller: Caller,
    path: ItemPath,
) -> Answer<StatusCode> {
    start_attempt(simulator, caller, path, |jobs| {
        let failed = |index: &usize| jobs[*index].conclusion != Some(Conclusion::Success);
        (0..jobs.len()).filter(failed).collect()
    })
}

/// Runs a job again, and the jobs that depend on it. Here that is every later job, because jobs run
/// one after another. The ID can come from an earlier attempt.
async fn rerun_job(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
) -> Answer<StatusCode> {
    let (run, first) = simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let (run, attempt, _) = find_job(state, repo, id)?;
        let position = attempt.jobs.iter().position(|job| job.id == id);
        Ok((run.id, position.expect("it was just found")))
    })?;
    let pick = |jobs: &[Job]| (first..jobs.len()).collect();
    start_attempt(State(simulator), caller, Path((owner, name, run)), pick)
}

fn start_attempt(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
    pick: impl Fn(&[Job]) -> Vec<usize>,
) -> Answer<StatusCode> {
    simulator.with(|state| {
        let repo = caller.write(state, (&owner, &name), "actions")?;
        let picked = pick(&find_run(state, repo, id)?.latest().jobs);
        let user = caller.user(state).clone();
        let refused = |message| Failure::new(StatusCode::FORBIDDEN, message);
        state.rerun(id, &user, &picked).map_err(refused)?;
        Ok(StatusCode::CREATED)
    })
}

async fn cancel(simulator: State<Simulator>, caller: Caller, path: ItemPath) -> Answer<Response> {
    stop(simulator, caller, path, false)
}

async fn force_cancel(
    simulator: State<Simulator>,
    caller: Caller,
    path: ItemPath,
) -> Answer<Response> {
    stop(simulator, caller, path, true)
}

fn stop(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): ItemPath,
    force: bool,
) -> Answer<Response> {
    simulator.with(|state| {
        let repo = caller.write(state, (&owner, &name), "actions")?;
        find_run(state, repo, id)?;
        if state.cancel(id, force) {
            Ok((StatusCode::ACCEPTED, Json(json!({}))).into_response())
        } else {
            Err(Failure::new(
                StatusCode::CONFLICT,
                "Cannot cancel a workflow run that is completed.",
            ))
        }
    })
}
