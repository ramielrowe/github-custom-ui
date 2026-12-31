use super::{Answer, Failure, PageQuery, access::Caller, counted, only};
use crate::{Simulator, state::Deployment};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

pub fn router() -> Router<Simulator> {
    Router::new()
        .route("/repos/{owner}/{repo}/environments", get(list_environments))
        .route("/repos/{owner}/{repo}/environments/{environment}", get(get_environment))
        .route(
            "/repos/{owner}/{repo}/environments/{environment}/deployment-branch-policies",
            get(list_branch_policies),
        )
        .route("/repos/{owner}/{repo}/deployments", get(list_deployments))
        .route("/repos/{owner}/{repo}/deployments/{id}", get(get_deployment))
        .route("/repos/{owner}/{repo}/deployments/{id}/statuses", get(list_statuses))
}

async fn list_environments(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let environments = repo.environments.values();
        let items =
            environments.map(|environment| state.environment_json(repo, environment)).collect();
        Ok(counted(&page, &state.urls.api, &uri, "environments", items))
    })
}

async fn get_environment(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, environment)): Path<(String, String, String)>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let environment = repo.environment(&environment).ok_or_else(Failure::not_found)?;
        Ok(Json(state.environment_json(repo, environment)))
    })
}

async fn list_branch_policies(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, environment)): Path<(String, String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "actions")?;
        let environment = repo.environment(&environment).ok_or_else(Failure::not_found)?;
        let branches = environment.branches.iter().flatten();
        let items = branches.map(|name| json!({ "id": 1, "name": name, "type": "branch" }));
        Ok(counted(&page, &state.urls.api, &uri, "branch_policies", items.collect()))
    })
}

#[derive(Deserialize)]
struct DeploymentQuery {
    environment: Option<String>,
    r#ref: Option<String>,
    sha: Option<String>,
}

impl DeploymentQuery {
    fn matches(&self, deployment: &Deployment) -> bool {
        let same = |wanted: &Option<String>, actual: &str| {
            wanted.as_deref().is_none_or(|wanted| wanted == actual)
        };
        (self.environment.as_ref())
            .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&deployment.environment))
            && same(&self.r#ref, &deployment.branch)
            && same(&self.sha, &deployment.sha)
    }
}

async fn list_deployments(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
    Query(query): Query<DeploymentQuery>,
) -> Answer<Response> {
    only(&uri, &["environment", "ref", "sha"])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "deployments")?;
        let deployments =
            repo.deployments.iter().rev().filter(|deployment| query.matches(deployment));
        let items = deployments.map(|deployment| state.deployment_json(repo, deployment)).collect();
        let (headers, items) = page.cut(&state.urls.api, &uri, items);
        Ok((headers, Json(items)).into_response())
    })
}

async fn get_deployment(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): Path<(String, String, u64)>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "deployments")?;
        let deployment = repo.deployments.iter().find(|deployment| deployment.id == id);
        Ok(Json(state.deployment_json(repo, deployment.ok_or_else(Failure::not_found)?)))
    })
}

async fn list_statuses(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, id)): Path<(String, String, u64)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "deployments")?;
        let deployment = repo.deployments.iter().find(|deployment| deployment.id == id);
        let deployment = deployment.ok_or_else(Failure::not_found)?;
        // Newest first.
        let statuses = deployment.statuses.iter().rev();
        let items =
            statuses.map(|status| state.deployment_status_json(repo, deployment, status)).collect();
        let (headers, items) = page.cut(&state.urls.api, &uri, items);
        Ok((headers, Json(items)).into_response())
    })
}
