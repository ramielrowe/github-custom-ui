use super::{
    common::{Link, Name, Page, RepoRef},
    repo_api::{RepoApi, cursor, is_served, page_number},
};
use crate::{
    error::{ApiError, ApiResult, ErrorCode},
    extract::{Path, Query},
    github_app::Owner,
    sessions::SignedIn,
};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use utoipa::{IntoParams, ToSchema};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Triage,
    Write,
    Maintain,
    Admin,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    pub owner: Name,
    pub name: Name,
    pub id: u64,
    pub private: bool,
    pub archived: bool,
    pub default_branch: String,
    /// What this person may do in the repo. Starting, re-running and cancelling runs needs `write`.
    pub access: Access,
    pub url: Link,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct RepoQuery {
    pub cursor: Option<String>,
    /// Matches part of the name.
    pub search: Option<String>,
}

/// How many of GitHub's pages one search reads. The cursor goes on from there.
const SEARCHED_PAGES: u32 = 10;

/// A search stops after the page with which it has this many matches.
const ENOUGH_MATCHES: usize = 30;

/// GitHub's description of a repo.
#[derive(Deserialize)]
pub struct GitHubRepo {
    id: u64,
    name: Name,
    owner: RepoOwner,
    private: bool,
    #[serde(default)]
    archived: bool,
    default_branch: String,
    permissions: Option<Permissions>,
    html_url: String,
}

#[derive(Deserialize)]
struct RepoOwner {
    login: Name,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Permissions {
    admin: bool,
    maintain: bool,
    push: bool,
    triage: bool,
}

impl From<Permissions> for Access {
    fn from(permissions: Permissions) -> Self {
        match permissions {
            Permissions { admin: true, .. } => Self::Admin,
            Permissions { maintain: true, .. } => Self::Maintain,
            Permissions { push: true, .. } => Self::Write,
            Permissions { triage: true, .. } => Self::Triage,
            _ => Self::Read,
        }
    }
}

impl GitHubRepo {
    /// Gives nothing for an address that is not a link, which GitHub does not send.
    fn convert(self) -> Option<Repo> {
        Some(Repo {
            owner: self.owner.login,
            name: self.name,
            id: self.id,
            private: self.private,
            archived: self.archived,
            default_branch: self.default_branch,
            access: self.permissions.unwrap_or_default().into(),
            url: Link::new(&self.html_url)?,
        })
    }
}

/// Finds the organization's installation of the app. There is none for people who cannot see any of
/// its repos.
async fn installation(person: &SignedIn) -> ApiResult<Option<u64>> {
    #[derive(Deserialize)]
    struct Installation {
        id: u64,
        account: Option<Owner>,
    }
    #[derive(Deserialize)]
    struct Installations {
        installations: Vec<Installation>,
    }
    // The app is private, so it has no other installations than this one.
    let list: Installations = person.get("/user/installations?per_page=100").await?;
    let ours = list.installations.into_iter().find(|each| {
        each.account.as_ref().is_some_and(|account| is_served(&person.state, &account.login))
    });
    Ok(ours.map(|installation| installation.id))
}

/// List the repos that this person can see and the app is installed on. A part can have no items and
/// still not be the last one, when `search` is given.
#[utoipa::path(get, path = "/repos", params(RepoQuery), responses((status = 200, body = Page<Repo>)))]
pub async fn list_repos(
    person: SignedIn,
    Query(input): Query<RepoQuery>,
) -> ApiResult<Json<Page<Repo>>> {
    #[derive(Deserialize)]
    struct Repos {
        repositories: Vec<GitHubRepo>,
    }
    let first = page_number(input.cursor.as_deref())?;
    let mut items = Vec::new();
    let Some(installation) = installation(&person).await? else {
        return Ok(Json(Page { items, next_cursor: None }));
    };
    // GitHub cannot search this list. A copy of each page is kept, so reading it again is free.
    let search = input.search.map(|text| text.to_lowercase());
    let pages = if search.is_some() { SEARCHED_PAGES } else { 1 };
    let mut next_cursor = None;
    for page in first..first.saturating_add(pages) {
        let path =
            format!("/user/installations/{installation}/repositories?per_page=100&page={page}");
        let (list, next): (Repos, _) = person.get_page(&path).await?;
        next_cursor = cursor(next);
        let found = list.repositories.into_iter().filter(|repo| {
            search.as_ref().is_none_or(|text| repo.name.to_lowercase().contains(text))
        });
        items.extend(found.filter_map(GitHubRepo::convert));
        if next_cursor.is_none() || items.len() >= ENOUGH_MATCHES {
            break;
        }
    }
    Ok(Json(Page { items, next_cursor }))
}

/// Every repo that this person can see through the app, by ID. One list for all repos costs less of the
/// person's hourly limit than a question about each repo.
pub async fn visible_repos(person: &SignedIn) -> ApiResult<HashMap<u64, Repo>> {
    #[derive(Deserialize)]
    struct Repos {
        repositories: Vec<GitHubRepo>,
    }
    let mut repos = HashMap::new();
    let Some(installation) = installation(person).await? else { return Ok(repos) };
    let mut next = Some("per_page=100".to_owned());
    while let Some(query) = next {
        let path = format!("/user/installations/{installation}/repositories?{query}");
        let (list, more): (Repos, _) = person.get_page(&path).await?;
        let list = list.repositories.into_iter().filter_map(GitHubRepo::convert);
        repos.extend(list.map(|repo| (repo.id, repo)));
        next = more;
    }
    Ok(repos)
}

/// Reads the repo that a handler is about.
pub async fn read_repo(repo: &RepoApi) -> ApiResult<Repo> {
    let answer: GitHubRepo = repo.get("").await?;
    answer.convert().ok_or_else(|| ApiError::internal("a repo's address is not a link"))
}

/// Finds a repo whose name could be another one by now. Gives none if the person cannot see it, or if it
/// left the organization.
pub async fn read_repo_by_id(person: &SignedIn, id: u64) -> ApiResult<Option<Repo>> {
    let answer: GitHubRepo = match person.get(&format!("/repositories/{id}")).await {
        Err(error) if matches!(error.code, ErrorCode::NotFound | ErrorCode::Forbidden) => {
            return Ok(None);
        }
        answer => answer?,
    };
    let is_ours = answer.id == id && is_served(&person.state, &answer.owner.login);
    Ok(answer.convert().filter(|_| is_ours))
}

#[utoipa::path(get, path = "/repos/{owner}/{name}", params(RepoRef), responses((status = 200, body = Repo)))]
pub async fn get_repo(person: SignedIn, Path(path): Path<RepoRef>) -> ApiResult<Json<Repo>> {
    let repo = RepoApi::new(person, path.owner, path.name)?;
    Ok(Json(read_repo(&repo).await?))
}
