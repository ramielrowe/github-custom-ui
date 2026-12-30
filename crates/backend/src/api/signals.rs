use super::common::RepoRef;
use crate::error::{ApiError, ApiResult};
use serde::Serialize;
use utoipa::ToSchema;

/// Says that something changed, never what it changed to. The browser asks for the new data itself.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChangeSignal {
    #[serde(rename_all = "camelCase")]
    Run {
        repo: RepoRef,
        run_id: u64,
    },
    #[serde(rename_all = "camelCase")]
    Job {
        repo: RepoRef,
        run_id: u64,
        job_id: u64,
    },
    Deployment {
        repo: RepoRef,
        environment: String,
    },
    #[serde(rename_all = "camelCase")]
    Approval {
        repo: RepoRef,
        approval_id: String,
    },
    /// Repos or permissions changed for this person.
    Access,
    /// Signals may have been missed, so everything on the page could be out of date.
    Refresh,
}

/// Follow changes as server-sent events. The data of each event is one `ChangeSignal`.
#[utoipa::path(
    get,
    path = "/signals",
    responses((status = 200, body = ChangeSignal, content_type = "text/event-stream"))
)]
pub async fn stream_signals() -> ApiResult<()> {
    Err(ApiError::not_implemented())
}
