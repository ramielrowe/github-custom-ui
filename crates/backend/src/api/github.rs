use crate::{
    error::{ApiError, ApiResult},
    extract::Query,
};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct GitHubQuery {
    /// A path on api.github.com with its query, such as `/repos/acme/web/releases?per_page=5`.
    pub path: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHubData {
    /// GitHub's answer, unchanged.
    pub data: serde_json::Value,
    /// The `path` of the next page, when GitHub says there is one.
    pub next_path: Option<String>,
}

/// Read something that this API does not cover. The backend allows only a list of GitHub paths.
#[utoipa::path(get, path = "/github", params(GitHubQuery), responses((status = 200, body = GitHubData)))]
pub async fn read_github(_query: Query<GitHubQuery>) -> ApiResult<Json<GitHubData>> {
    Err(ApiError::not_implemented())
}
