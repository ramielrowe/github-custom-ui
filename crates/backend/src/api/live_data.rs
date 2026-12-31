use super::{common::RepoRef, repo_api::RepoApi, repos::read_repo, runs::RunPath};
use crate::{
    error::ApiResult,
    extract::{Path, Query},
    live_data::Attempt,
    sessions::SignedIn,
};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};

/// What the jobs of one attempt of a run published while they ran.
#[derive(Debug, Serialize, ToSchema)]
pub struct LiveData {
    /// The latest value of each name from each job.
    pub items: Vec<LiveValue>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveValue {
    pub job_id: u64,
    pub name: String,
    /// Any script in the job can have written this, so it is only for showing.
    #[serde(serialize_with = "as_json")]
    #[schema(value_type = serde_json::Value)]
    pub value: Arc<RawValue>,
    pub updated_at: DateTime<Utc>,
}

fn as_json<S: serde::Serializer>(value: &RawValue, serializer: S) -> Result<S::Ok, S::Error> {
    value.serialize(serializer)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct LiveDataQuery {
    pub attempt: u64,
    /// Leave it out for every name.
    pub name: Option<String>,
}

/// Read what jobs publish while they run. It is forgotten 24 hours after the last update, and can be lost
/// earlier.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/live-data",
    params(RunPath, LiveDataQuery),
    responses((status = 200, body = LiveData))
)]
pub async fn read_live_data(
    person: SignedIn,
    Path(path): Path<RunPath>,
    Query(input): Query<LiveDataQuery>,
) -> ApiResult<Json<LiveData>> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let repo_id = visible_repo(&api).await?;
    let attempt = Attempt { repo_id, run_id: path.run_id, attempt: input.attempt };
    let mut items = api.person.state.live_data.read(attempt).await?;
    if let Some(name) = input.name {
        items.retain(|item| item.name == name);
    }
    Ok(Json(LiveData { items }))
}

/// Pages ask often while a job publishes, so the answer about the person's access counts for a minute.
async fn visible_repo(api: &RepoApi) -> ApiResult<u64> {
    let RepoRef { owner, name } = &api.repo;
    let key = (api.person.person.id, format!("{}/{}", &**owner, &**name).to_lowercase());
    let known = &api.person.state.live_data.visible_repos;
    if let Some(id) = known.get(&key) {
        return Ok(id);
    }
    let id = read_repo(api).await?.id;
    known.insert(key, id);
    Ok(id)
}
