//! Approvals are a preview. Both styles have to work before this part is frozen, so it can still
//! change after version 1 of the rest.
//!
//! Pages should follow the permissions and flags here, and not decide by `style`.

use super::{
    common::{FullName, Link, Name, Page, Permission, Person, RepoRef, Sha},
    repo_api::{RepoApi, encode},
    repos::{Repo, read_repo, read_repo_by_id, visible_repos},
    session::ActionName,
    workflows,
};
use crate::{
    AppState,
    approvals::{
        Head, announce, load_rules,
        policy::access_problem,
        read_head,
        store::{self, Row},
        viewer::{Viewer, not_waiting},
    },
    audit,
    error::{ApiError, ApiResult, ErrorCode},
    extract::{self, Path, Query},
    sessions::SignedIn,
};
use axum::Json;
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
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
    /// Null until `state` is `done`, and also after that if someone deleted the run on GitHub.
    pub outcome: Option<ApprovalOutcome>,
    /// What went wrong with the approval itself, written for people.
    pub warning: Option<String>,
    /// The commit of the last approval that was deployed there, to compare with. Null if there is none, or
    /// if this request is not waiting any more.
    pub deployed_sha: Option<Sha>,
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

/// How many approvals one part of a list has.
const PAGE_SIZE: usize = 30;

/// How often one request reads that many, to find the ones that this person can approve. The cursor goes
/// on from there.
const SEARCHED_PAGES: usize = 5;

/// How many repos one request can name.
const MOST_REPOS: usize = 100;

/// Up to this many repos are read one by one.
const FEW_REPOS: usize = 10;

const LONGEST_NAME: usize = 255;
const LONGEST_COMMENT: usize = 2000;

/// GitHub can need a moment until a new run can be read, so a missing one is not deleted at once.
const RUN_DELAY: TimeDelta = TimeDelta::hours(1);

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

/// Gives none for an empty comment.
fn read_comment(comment: Option<String>) -> ApiResult<Option<String>> {
    let comment = comment.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    match &comment {
        Some(text) if text.chars().count() > LONGEST_COMMENT => {
            Err(invalid(format!("The comment has more than {LONGEST_COMMENT} characters")))
        }
        // The database cannot keep it.
        Some(text) if text.contains('\0') => Err(invalid("The comment is not plain text")),
        _ => Ok(comment),
    }
}

/// Asks GitHub which deployments have ended since we last looked. Webhooks can get lost, so nothing else
/// would tell. Trouble leaves an approval as it is.
async fn catch_up(person: &SignedIn, repos: &HashMap<u64, Repo>) -> ApiResult<()> {
    #[derive(Deserialize)]
    struct Attempt {
        status: Option<String>,
        conclusion: Option<String>,
    }
    let database = &person.state.database;
    store::end_lost(database).await?;
    let ids: Vec<_> = repos.keys().copied().map(store::id).collect();
    let active = store::active(database, &ids).await?;
    let checks = active.iter().map(|row| async move {
        let repo = u64::try_from(row.repo_id).ok().and_then(|id| repos.get(&id));
        let (Some(repo), Some(run_id)) = (repo, row.run_id) else { return Ok(()) };
        let api = RepoApi::new(person.clone(), repo.owner.clone(), repo.name.clone())?;
        // Only the first attempt could use the approval.
        let outcome = match api.get(&format!("/actions/runs/{run_id}/attempts/1")).await {
            Ok(Attempt { status, conclusion }) if status.as_deref() == Some("completed") => {
                match conclusion.as_deref() {
                    Some("success") => Some("success"),
                    Some("cancelled") => Some("cancelled"),
                    _ => Some("failure"),
                }
            }
            Err(error) if error.code == ErrorCode::NotFound => {
                if row.decided_at.is_none_or(|at| Utc::now() - at < RUN_DELAY) {
                    return Ok(());
                }
                None
            }
            _ => return Ok(()),
        };
        store::ended(database, row.id, outcome).await?;
        ApiResult::Ok(())
    });
    try_join_all(checks).await.map(drop)
}

/// List approvals across repos, newest first. A part can have no items and still not be the last one,
/// when `canApprove` is given.
#[utoipa::path(get, path = "/approvals", params(ApprovalQuery), responses((status = 200, body = Page<Approval>)))]
pub async fn list_approvals(
    person: SignedIn,
    Query(input): Query<ApprovalQuery>,
) -> ApiResult<Json<Page<Approval>>> {
    let mut before = match &input.cursor {
        Some(cursor) => Some(cursor.parse().map_err(|_| invalid("The cursor is not valid"))?),
        None => None,
    };
    if input.repo.len() > MOST_REPOS {
        return Err(invalid(format!("Ask for at most {MOST_REPOS} repos")));
    }
    let nothing = Page { items: Vec::new(), next_cursor: None };
    let mut states = input.state;
    if input.can_approve {
        if !states.is_empty() && !states.contains(&ApprovalState::Requested) {
            return Ok(Json(nothing));
        }
        states = vec![ApprovalState::Requested];
    }
    let states: Vec<String> =
        states.iter().filter_map(|state| json!(state).as_str().map(str::to_owned)).collect();

    let repos = if input.repo.is_empty() {
        repos_with_approvals(&person).await?
    } else {
        find_repos(&person, &input.repo).await?
    };
    catch_up(&person, &repos).await?;
    let ids: Vec<_> = repos.keys().copied().map(store::id).collect();

    let database = person.state.database.clone();
    let mut viewer = Viewer::new(person);
    let mut items = Vec::new();
    for _ in 0..SEARCHED_PAGES {
        let environment = input.environment.as_deref();
        // One more than needed says whether there are more.
        let most = PAGE_SIZE as i64 + 1;
        let mut rows = store::list(&database, &ids, environment, &states, before, most).await?;
        let is_last = rows.len() <= PAGE_SIZE;
        rows.truncate(PAGE_SIZE);
        for row in rows {
            let id = row.id;
            let Some(repo) = u64::try_from(row.repo_id).ok().and_then(|id| repos.get(&id)) else {
                continue;
            };
            let approval = viewer.describe(repo, row).await?;
            before = Some(id);
            if !input.can_approve || approval.can_approve.allowed {
                items.push(approval);
            }
        }
        if is_last {
            return Ok(Json(Page { items, next_cursor: None }));
        }
        // Without a filter, this is always after the first round.
        if items.len() >= PAGE_SIZE {
            break;
        }
    }
    Ok(Json(Page { items, next_cursor: before.map(|id: i64| id.to_string()) }))
}

async fn find_repos(person: &SignedIn, names: &[FullName]) -> ApiResult<HashMap<u64, Repo>> {
    let found = try_join_all(names.iter().map(|name| find_repo(person, name))).await?;
    Ok(found.into_iter().flatten().map(|repo| (repo.id, repo)).collect())
}

/// The repos that can matter for a list. Reading all of a person's repos can take many requests, so this
/// asks for single ones as long as few have approvals.
async fn repos_with_approvals(person: &SignedIn) -> ApiResult<HashMap<u64, Repo>> {
    let database = &person.state.database;
    let known = store::repos(database, FEW_REPOS as i64 + 1).await?;
    if known.len() > FEW_REPOS {
        return visible_repos(person).await;
    }
    let read = known.into_iter().map(|id| find_repo_by_id(person, id));
    let found = try_join_all(read).await?;
    Ok(found.into_iter().flatten().map(|repo| (repo.id, repo)).collect())
}

/// Finds the repo of an approval, and remembers the name that it has now.
async fn find_repo_by_id(person: &SignedIn, id: i64) -> ApiResult<Option<Repo>> {
    let repo = read_repo_by_id(person, id.try_into().map_err(ApiError::internal)?).await?;
    if let Some(repo) = &repo {
        store::rename(&person.state.database, id, &repo.owner, &repo.name).await?;
    }
    Ok(repo)
}

/// Gives none for a repo that this person cannot see.
async fn find_repo(person: &SignedIn, name: &FullName) -> ApiResult<Option<Repo>> {
    let (owner, name) = name.split_once('/').ok_or_else(|| invalid("This is not a repo"))?;
    let part = |text: &str| Name::try_from(text.to_owned()).map_err(invalid);
    let repo = match RepoApi::new(person.clone(), part(owner)?, part(name)?) {
        Ok(api) => read_repo(&api).await,
        Err(error) => Err(error),
    };
    let repo = match repo {
        Err(error) if matches!(error.code, ErrorCode::NotFound | ErrorCode::Forbidden) => {
            return Ok(None);
        }
        repo => repo?,
    };
    // Approvals are found by the name, so it has to be the one that the repo has now.
    store::rename(&person.state.database, store::id(repo.id), &repo.owner, &repo.name).await?;
    Ok(Some(repo))
}

/// An approval that the person can see, with its repo as it is now.
struct Found {
    api: RepoApi,
    repo: Repo,
    row: Row,
}

async fn find(person: &SignedIn, path: &ApprovalPath) -> ApiResult<Found> {
    // Also for one that the person cannot see, so that nobody learns that it exists.
    let missing = || ApiError::new(ErrorCode::NotFound, "There is no such approval");
    let id = path.approval_id.parse().map_err(|_| missing())?;
    let row = store::find(&person.state.database, id).await?.ok_or_else(missing)?;
    let repo = find_repo_by_id(person, row.repo_id).await?.ok_or_else(missing)?;
    let api = RepoApi::new(person.clone(), repo.owner.clone(), repo.name.clone())?;
    Ok(Found { api, repo, row })
}

/// Reads an approval again after a change.
async fn show(api: &RepoApi, repo: &Repo, id: i64) -> ApiResult<Json<Approval>> {
    let row = store::find(&api.person.state.database, id).await?;
    let row = row.ok_or_else(|| ApiError::internal("an approval is gone"))?;
    Ok(Json(Viewer::new(api.person.clone()).describe(repo, row).await?))
}

#[utoipa::path(get, path = "/approvals/{approvalId}", params(ApprovalPath), responses((status = 200, body = Approval)))]
pub async fn get_approval(
    person: SignedIn,
    Path(path): Path<ApprovalPath>,
) -> ApiResult<Json<Approval>> {
    let Found { api, repo, row } = find(&person, &path).await?;
    let repos = HashMap::from([(repo.id, repo)]);
    catch_up(&person, &repos).await?;
    show(&api, &repos[&repo_id(&row)?], row.id).await
}

fn repo_id(row: &Row) -> ApiResult<u64> {
    row.repo_id.try_into().map_err(ApiError::internal)
}

fn forbidden(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Forbidden, message)
}

/// The commit to deploy, which has to be on the default branch. That does not say that it was reviewed
/// by itself, because a merged pull request can bring several commits.
async fn choose_commit(
    api: &RepoApi,
    branch: &str,
    head: Head,
    sha: Option<Sha>,
) -> ApiResult<Sha> {
    #[derive(Deserialize)]
    struct Comparison {
        status: String,
    }
    let newest = head.commit.sha;
    let Some(sha) = sha else { return Ok(newest) };
    // The second page leaves out the changed files, which can be many.
    let path = format!("/compare/{}...{}?per_page=1&page=2", &*sha, &*newest);
    let is_there = match api.get::<Comparison>(&path).await {
        Ok(comparison) => matches!(&*comparison.status, "ahead" | "identical"),
        Err(error) if error.code == ErrorCode::NotFound => false,
        Err(error) => return Err(error),
    };
    if !is_there {
        return Err(invalid(format!("This commit is not on the branch {branch}")));
    }
    Ok(sha)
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
    person: SignedIn,
    Path(path): Path<RepoRef>,
    extract::Json(body): extract::Json<RequestApprovalBody>,
) -> ApiResult<Json<Approval>> {
    #[derive(Deserialize)]
    struct GitHubEnvironment {
        name: String,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Requested {
        approval_id: i64,
    }
    let RequestApprovalBody { environment, sha, comment } = body;
    if environment.is_empty() || environment.len() > LONGEST_NAME {
        return Err(invalid("Name an environment"));
    }
    let comment = read_comment(comment)?;
    let api = RepoApi::new(person, path.owner, path.name)?;
    let details = json!({ "environment": &environment, "sha": &sha });

    let work_api = api.clone();
    let work = async move {
        let api = work_api;
        let repo = read_repo(&api).await?;
        if let Some(problem) = access_problem(&api, &repo, ActionName::ApprovalRequest) {
            return Err(forbidden(problem));
        }
        let head = read_head(&api, &repo.default_branch).await?;
        let head = head.ok_or_else(|| invalid("This repo has no commits yet"))?;
        let rules = load_rules(&api, &head).await?;
        let rules =
            rules.transpose().map_err(|mistake| ApiError::new(ErrorCode::Conflict, mistake))?;
        if rules.and_then(|rules| rules.find(&environment).cloned()).is_none() {
            return Err(invalid("Deployments to this environment need no approval here"));
        }
        let address = format!("/environments/{}", encode(&environment));
        let environment: GitHubEnvironment = api.get(&address).await.map_err(|error| {
            let is_missing = error.code == ErrorCode::NotFound;
            if is_missing { invalid("The repo has no such environment") } else { error }
        })?;
        let sha = choose_commit(&api, &repo.default_branch, head, sha).await?;
        let state = &api.person.state;
        let new = store::NewRequest {
            repo_id: repo.id,
            repo: RepoRef { owner: repo.owner, name: repo.name },
            environment: environment.name,
            sha,
            comment,
        };
        let id = store::request(&state.database, &new, &api.person.person).await?;
        let message = "Someone has asked for this deployment already, and it is still waiting";
        let approval_id = id.ok_or_else(|| ApiError::new(ErrorCode::Conflict, message))?;
        announce_id(state, approval_id).await;
        Ok(Requested { approval_id })
    };
    let done = audit::change(&api, ActionName::ApprovalRequest, details, work).await?;
    show(&api, &read_repo(&api).await?, done.approval_id).await
}

async fn announce_id(state: &AppState, id: i64) {
    match store::find(&state.database, id).await {
        Ok(Some(row)) => announce(state, &row).await,
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "could not announce a change of an approval"),
    }
}

/// What the audit log says about a change of an approval. Comments are not in it.
fn details(row: &Row) -> Value {
    json!({ "approvalId": row.id, "environment": row.environment, "sha": row.sha })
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
    person: SignedIn,
    Path(path): Path<ApprovalPath>,
    extract::Json(body): extract::Json<DecideApprovalBody>,
) -> ApiResult<Json<Approval>> {
    let comment = read_comment(body.comment)?;
    let Found { api, repo, row } = find(&person, &path).await?;
    let id = row.id;
    let work = start_approved(api.clone(), repo.clone(), row.clone(), body.sha, comment);
    audit::change(&api, ActionName::ApprovalApprove, details(&row), work).await?;
    show(&api, &repo, id).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    run_id: u64,
}

async fn start_approved(
    api: RepoApi,
    repo: Repo,
    row: Row,
    sha: Sha,
    comment: Option<String>,
) -> ApiResult<Started> {
    let state = &api.person.state;
    let database = &state.database;
    let mut viewer = Viewer::new(api.person.clone());
    if let Some(problem) = viewer.problems(&api, &repo, &row).await?.approve {
        return Err(problem);
    }
    if *sha != *row.sha {
        return Err(ApiError::new(ErrorCode::Conflict, "This request is for another commit"));
    }
    let rule = viewer.rule(&api, &repo, &row.environment).await??;
    let branch = &repo.default_branch;
    // From here on, nobody else can approve it too.
    let by = &api.person.person;
    if !store::approve(database, row.id, by, comment.as_deref(), &rule, branch).await? {
        return Err(not_waiting());
    }
    // A tag can have the same name as the branch.
    let request = json!({ "ref": format!("refs/heads/{branch}") });
    let started = workflows::start(&api, &rule.workflow, &request).await;
    let result = match started {
        Ok(run_id) => match store::started(database, row.id, run_id).await {
            Ok(true) => Ok(Started { run_id }),
            Ok(false) => Err(ApiError::internal("GitHub took too long to start a deployment")),
            Err(error) => Err(error.into()),
        },
        Err(error) => {
            let is_refusal = matches!(
                error.code,
                ErrorCode::Forbidden
                    | ErrorCode::NotFound
                    | ErrorCode::InvalidRequest
                    | ErrorCode::Conflict
                    | ErrorCode::RateLimited
                    | ErrorCode::NotSignedIn
            );
            // It cannot wait again if someone has asked for the same thing since.
            if is_refusal && store::take_back(database, row.id).await.is_ok() {
                Err(error)
            } else {
                store::not_started(database, row.id).await?;
                let message = "GitHub did not say whether the deployment started, so it was \
                               stopped. Ask for a new one";
                Err(ApiError::new(ErrorCode::GithubUnavailable, message))
            }
        }
    };
    announce(state, &row).await;
    result
}

#[utoipa::path(
    post,
    path = "/approvals/{approvalId}/reject",
    params(ApprovalPath),
    request_body = DecideApprovalBody,
    responses((status = 200, body = Approval))
)]
pub async fn reject(
    person: SignedIn,
    Path(path): Path<ApprovalPath>,
    extract::Json(body): extract::Json<DecideApprovalBody>,
) -> ApiResult<Json<Approval>> {
    let comment = read_comment(body.comment)?;
    let found = find(&person, &path).await?;
    let (api, repo, row) = (found.api.clone(), found.repo.clone(), found.row.clone());
    let work = async move {
        let state = &api.person.state;
        let mut viewer = Viewer::new(api.person.clone());
        if let Some(problem) = viewer.problems(&api, &repo, &row).await?.reject {
            return Err(problem);
        }
        if *body.sha != *row.sha {
            return Err(ApiError::new(ErrorCode::Conflict, "This request is for another commit"));
        }
        let by = &api.person.person;
        if !store::reject(&state.database, row.id, by, comment.as_deref()).await? {
            return Err(not_waiting());
        }
        announce(state, &row).await;
        Ok(())
    };
    let details = details(&found.row);
    audit::change(&found.api, ActionName::ApprovalReject, details, work).await?;
    show(&found.api, &found.repo, found.row.id).await
}

/// Withdraw a request. Only the person who asked can do it.
#[utoipa::path(
    post,
    path = "/approvals/{approvalId}/cancel",
    params(ApprovalPath),
    responses((status = 200, body = Approval))
)]
pub async fn cancel_approval(
    person: SignedIn,
    Path(path): Path<ApprovalPath>,
) -> ApiResult<Json<Approval>> {
    let found = find(&person, &path).await?;
    let row = found.row.clone();
    let work = async move {
        if let Some(problem) = Viewer::new(person.clone()).cancel_problem(&row) {
            return Err(problem);
        }
        if !store::cancel(&person.state.database, row.id).await? {
            return Err(not_waiting());
        }
        announce(&person.state, &row).await;
        Ok(())
    };
    let details = details(&found.row);
    audit::change(&found.api, ActionName::ApprovalCancel, details, work).await?;
    show(&found.api, &found.repo, found.row.id).await
}
