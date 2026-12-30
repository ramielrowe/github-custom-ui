use super::common::{Link, Name, Page, RepoRef};
use crate::{
    error::{ApiError, ApiResult},
    extract::{Path, Query},
};
use axum::Json;
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Serialize, ToSchema)]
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

/// List the repos that this person can see and the app is installed on.
#[utoipa::path(get, path = "/repos", params(RepoQuery), responses((status = 200, body = Page<Repo>)))]
pub async fn list_repos(_query: Query<RepoQuery>) -> ApiResult<Json<Page<Repo>>> {
    Err(ApiError::not_implemented())
}

#[utoipa::path(get, path = "/repos/{owner}/{name}", params(RepoRef), responses((status = 200, body = Repo)))]
pub async fn get_repo(_path: Path<RepoRef>) -> ApiResult<Json<Repo>> {
    Err(ApiError::not_implemented())
}
