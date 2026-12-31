use super::{
    approvals::ApprovalPolicy,
    common::{Link, Page, PageQuery, Person, RepoRef, Sha},
    repo_api::RepoApi,
    repos::{Repo, read_repo},
};
use crate::{
    approvals::{
        policy::{BranchLimit, RepoPolicy},
        rules::same_environment,
        store,
    },
    error::{ApiError, ApiResult},
    extract::{Path, Query},
    sessions::{Account, SignedIn},
};
use axum::Json;
use chrono::{DateTime, Utc};
use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    /// What the deployment does, such as `deploy:frontend`. GitHub's own deployments of jobs have
    /// `deploy`.
    pub task: String,
    /// What the workflow that made the deployment wrote about it, in any form. Null when it wrote
    /// nothing. Only people and workflows that can write deployments can set it.
    pub payload: Value,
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

/// Each deployment on a page needs its own request, and all of them run at the same time.
const PAGE_SIZE: u32 = 20;

#[derive(Deserialize)]
struct GitHubDeployment {
    id: u64,
    environment: String,
    r#ref: String,
    sha: Sha,
    description: Option<String>,
    #[serde(default)]
    task: String,
    #[serde(default)]
    payload: Value,
    creator: Option<Account>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Status {
    state: String,
    environment_url: Option<String>,
    log_url: Option<String>,
    target_url: Option<String>,
    created_at: DateTime<Utc>,
}

impl DeploymentState {
    fn from_github(state: &str) -> Self {
        match state {
            "pending" | "queued" | "waiting" => Self::Pending,
            "in_progress" => Self::Running,
            "success" => Self::Success,
            "failure" | "error" => Self::Failure,
            "inactive" => Self::Inactive,
            _ => Self::Unknown,
        }
    }
}

impl Status {
    /// Actions links the status to its job, and GitHub names the run nowhere else.
    /// Anyone who can write statuses can put another address there, so it has to be in the
    /// organization. The name of the repo can be an earlier one.
    fn run_id(&self, organization: &str) -> Option<u64> {
        let link =
            [&self.log_url, &self.target_url].into_iter().flatten().find(|url| !url.is_empty());
        let (start, rest) = link?.split_at_checked(organization.len())?;
        if !start.eq_ignore_ascii_case(organization) {
            return None;
        }
        let (_repo, rest) = rest.split_once('/')?;
        let rest = rest.strip_prefix("actions/runs/")?;
        rest.split(['/', '?', '#']).next()?.parse().ok()
    }
}

/// GitHub gives an empty object or text when there is nothing, and passes on text that holds JSON.
fn read_payload(payload: Value) -> Value {
    let payload = match payload {
        // Other text can look like JSON too, such as the version 1.10.
        Value::String(text) => match serde_json::from_str(&text) {
            Ok(json @ (Value::Object(_) | Value::Array(_))) => json,
            _ => Value::String(text),
        },
        other => other,
    };
    match &payload {
        Value::String(text) if text.is_empty() => Value::Null,
        Value::Object(fields) if fields.is_empty() => Value::Null,
        _ => payload,
    }
}

impl GitHubDeployment {
    /// Asks for the newest statuses, because the deployment itself does not say how it went.
    async fn complete(self, api: &RepoApi) -> ApiResult<Deployment> {
        let statuses: Vec<Status> =
            api.get(&format!("/deployments/{}/statuses?per_page=10", self.id)).await?;
        let status = statuses.first();
        let web = &api.person.state.github.urls.web;
        let organization = format!("{web}/{}/", &*api.repo.owner);
        Ok(Deployment {
            id: self.id,
            repo: api.repo.clone(),
            environment: self.environment,
            r#ref: self.r#ref,
            sha: self.sha,
            description: self.description.filter(|text| !text.is_empty()),
            task: self.task,
            payload: read_payload(self.payload),
            state: status.map_or(DeploymentState::Pending, |status| {
                DeploymentState::from_github(&status.state)
            }),
            created_by: Person::from_github(self.creator),
            created_at: self.created_at,
            updated_at: status.map_or(self.updated_at, |status| status.created_at),
            // The status of a deployment that was replaced can lack the links that earlier ones have.
            run_id: statuses.iter().find_map(|status| status.run_id(&organization)),
            environment_url: statuses
                .iter()
                .find_map(|status| Link::new(status.environment_url.as_deref()?)),
        })
    }
}

async fn complete(
    api: &RepoApi,
    repo_id: u64,
    list: Vec<GitHubDeployment>,
) -> ApiResult<Vec<Deployment>> {
    let mut list = try_join_all(list.into_iter().map(|each| each.complete(api))).await?;
    let runs: Vec<_> = list.iter().filter_map(|each| each.run_id).map(store::id).collect();
    if runs.is_empty() {
        return Ok(list);
    }
    // GitHub names the newest commit at the time, and not the one that was approved.
    for (run, environment, sha) in
        store::deployed(&api.person.state.database, store::id(repo_id), &runs).await?
    {
        let sha = Sha::try_from(sha).map_err(ApiError::internal)?;
        for each in &mut list {
            let is_same = same_environment(&each.environment, &environment);
            if is_same && each.run_id.map(store::id) == Some(run) {
                each.sha = sha.clone();
            }
        }
    }
    Ok(list)
}

#[derive(Deserialize)]
struct GitHubEnvironment {
    name: String,
    html_url: String,
    deployment_branch_policy: Option<BranchLimit>,
}

impl GitHubEnvironment {
    async fn complete(
        self,
        api: &RepoApi,
        repo: &Repo,
        policy: Option<&RepoPolicy>,
    ) -> ApiResult<Option<Environment>> {
        let filters = [("environment", Some(&*self.name))];
        let convert = |list: Vec<GitHubDeployment>| list;
        let latest = api.list("/deployments", &filters, 1, None, convert).await?;
        let latest_deployment = complete(api, repo.id, latest.items).await?.into_iter().next();
        let approval = match policy {
            Some(policy) => {
                let limit = self.deployment_branch_policy.as_ref();
                policy.describe(api, repo, &self.name, limit).await?
            }
            None => None,
        };
        let Some(url) = Link::new(&self.html_url) else { return Ok(None) };
        let repo = api.repo.clone();
        Ok(Some(Environment { repo, name: self.name, latest_deployment, approval, url }))
    }
}

#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/environments",
    params(RepoRef, PageQuery),
    responses((status = 200, body = Page<Environment>))
)]
pub async fn list_environments(
    person: SignedIn,
    Path(path): Path<RepoRef>,
    Query(input): Query<PageQuery>,
) -> ApiResult<Json<Page<Environment>>> {
    #[derive(Deserialize)]
    struct Environments {
        environments: Vec<GitHubEnvironment>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let convert = |list: Environments| list.environments;
    let page = api.list("/environments", &[], PAGE_SIZE, input.cursor.as_deref(), convert).await?;
    let repo = read_repo(&api).await?;
    let policy = RepoPolicy::load(&api, &repo).await?;
    let items = page.items.into_iter().map(|each| each.complete(&api, &repo, policy.as_ref()));
    let items = try_join_all(items).await?.into_iter().flatten().collect();
    Ok(Json(Page { items, next_cursor: page.next_cursor }))
}

/// List deployments, newest first.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/deployments",
    params(RepoRef, DeploymentQuery),
    responses((status = 200, body = Page<Deployment>))
)]
pub async fn list_deployments(
    person: SignedIn,
    Path(path): Path<RepoRef>,
    Query(input): Query<DeploymentQuery>,
) -> ApiResult<Json<Page<Deployment>>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let filters = [("environment", input.environment.as_deref()), ("sha", input.sha.as_deref())];
    let convert = |list: Vec<GitHubDeployment>| list;
    let page =
        api.list("/deployments", &filters, PAGE_SIZE, input.cursor.as_deref(), convert).await?;
    let items = complete(&api, read_repo(&api).await?.id, page.items).await?;
    Ok(Json(Page { items, next_cursor: page.next_cursor }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_payload_can_be_text_or_nothing() {
        assert_eq!(read_payload(json!({ "service": "api" })), json!({ "service": "api" }));
        assert_eq!(read_payload(json!(r#"{"service":"api"}"#)), json!({ "service": "api" }));
        for text in ["by hand", "1.10", "null"] {
            assert_eq!(read_payload(json!(text)), json!(text));
        }
        for nothing in [json!({}), json!(""), json!("{}"), json!(null)] {
            assert_eq!(read_payload(nothing), Value::Null);
        }
    }

    #[test]
    fn the_run_comes_from_the_link_of_the_status() {
        let run_id = |log: &str, target: &str| {
            let status = json!({
                "state": "success", "created_at": "2026-12-30T12:00:00Z",
                "environment_url": null, "log_url": log, "target_url": target,
            });
            serde_json::from_value::<Status>(status).unwrap().run_id("https://github.com/acme/")
        };
        let run = "https://github.com/acme/web/actions/runs/12";
        assert_eq!(run_id(&format!("{run}/job/34"), ""), Some(12));
        assert_eq!(run_id("", run), Some(12));
        assert_eq!(run_id("https://github.com/Acme/Web/actions/runs/12", ""), Some(12));
        assert_eq!(run_id("https://example.com/deploys/12", ""), None);
        assert_eq!(run_id("https://evil.example/acme/web/actions/runs/12", ""), None);
        assert_eq!(run_id("https://github.com/acme/old-name/actions/runs/12", ""), Some(12));
        assert_eq!(run_id("https://github.com/other/web/actions/runs/12", ""), None);
        assert_eq!(run_id("https://github.com/acme/web/x/actions/runs/12", ""), None);
        assert_eq!(run_id("", ""), None);
    }
}
