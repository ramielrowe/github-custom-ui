use super::common::RepoRef;
use crate::{AppState, sessions::SignedIn};
use axum::{
    extract::State,
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use utoipa::ToSchema;

/// Says that something changed, never what it changed to. The browser asks for the new data itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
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
    /// A job of the run published live data.
    #[serde(rename_all = "camelCase")]
    LiveData {
        repo: RepoRef,
        run_id: u64,
    },
    /// Repos or permissions changed for this person.
    Access,
    /// Signals may have been missed, so everything on the page could be out of date.
    Refresh,
}

/// Follow changes as server-sent events. The data of each event is one `ChangeSignal`. The stream
/// says nothing about changes from before it opened.
#[utoipa::path(
    get,
    path = "/signals",
    responses((status = 200, body = ChangeSignal, content_type = "text/event-stream"))
)]
pub async fn stream_signals(State(state): State<AppState>, person: SignedIn) -> impl IntoResponse {
    // Proxies can hold the answer back until its first content, and the page waits for it.
    let connected = Event::default().comment("connected");
    let changes = state.live.follow(person);
    let events = stream::iter([Ok(connected)])
        .chain(changes.map(|signal| Event::default().json_data(signal)));
    // Regular comments keep proxies from closing the connection, and tell the page that it still works.
    let keep_alive = KeepAlive::new().interval(Duration::from_secs(15));
    // nginx would hold the events back without this.
    ([("x-accel-buffering", "no")], Sse::new(events).keep_alive(keep_alive))
}
