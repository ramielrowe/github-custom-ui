//! Receives GitHub's webhooks. They only say that something changed, and nothing in them is kept.

pub mod replay;

use crate::{
    AppState,
    api::{
        common::{Name, RepoRef},
        signals::ChangeSignal,
    },
    approvals::{self, store},
    github_app::GitHubApp,
    live::{self, Change},
};
use axum::{
    body::{Body, HttpBody, to_bytes},
    extract::State,
    http::{HeaderMap, StatusCode},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use sha2::Sha256;
use std::time::Duration;
use tokio::{sync::Semaphore, time::timeout};

/// Anyone can send something here, so this is far below the 25 MB that GitHub may send. The events
/// that we use have a few dozen KB.
const LARGEST: usize = 1024 * 1024;

/// GitHub sends the whole webhook at once. Without a limit, unfinished ones would pile up and keep the
/// backend from stopping.
const PATIENCE: Duration = Duration::from_secs(3);

/// How many webhooks can be in memory at once. GitHub gets an error for more, and they are replayed.
/// So someone who keeps sending unfinished webhooks can hold up live updates, but nothing else.
static SLOTS: Semaphore = Semaphore::const_new(64);

/// GitHub shows the answer to the owners of the app, and it is easy to find there when something is
/// wrong.
type Answer = (StatusCode, &'static str);

pub async fn receive(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Answer {
    match handle(&state, &headers, body).await {
        Ok(()) => (StatusCode::OK, "ok"),
        Err(refused) => refused,
    }
}

async fn handle(state: &AppState, headers: &HeaderMap, body: Body) -> Result<(), Answer> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let unsigned = (StatusCode::UNAUTHORIZED, "The signature is missing or wrong");
    let signature = header("x-hub-signature-256").and_then(|text| text.strip_prefix("sha256="));
    let signature = signature.and_then(|text| hex::decode(text).ok());
    let signature = signature.filter(|bytes| bytes.len() == 32).ok_or(unsigned)?;
    let too_large = (StatusCode::PAYLOAD_TOO_LARGE, "The webhook is too large");
    if body.size_hint().lower() > LARGEST as u64 {
        return Err(too_large);
    }
    let failed = |cause: &dyn std::fmt::Display| {
        tracing::error!(%cause, "a webhook could not be handled");
        (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong")
    };
    let app = GitHubApp::load(state).await.map_err(|error| failed(&error))?;
    let secret = app.and_then(|app| app.webhook_secret).ok_or(unsigned)?;
    let busy = (StatusCode::SERVICE_UNAVAILABLE, "Too many webhooks at once");
    let _slot = SLOTS.try_acquire().map_err(|_| busy)?;
    let body = timeout(PATIENCE, to_bytes(body, LARGEST))
        .await
        .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "The webhook did not arrive in time"))?
        .map_err(|_| too_large)?;
    if !is_signed(&secret, &body, &signature) {
        return Err(unsigned);
    }

    let event = header("x-github-event").unwrap_or_default();
    let change = change(event, &body).map_err(|cause| {
        tracing::error!(%cause, event, "a webhook was not understood");
        (StatusCode::BAD_REQUEST, "The webhook was not understood")
    })?;
    let Some(change) = change else { return Ok(()) };
    live::publish(&state.database, &change).await.map_err(|error| failed(&error))?;
    // The end of a run can also be the end of a deployment that was approved.
    if let Change { repo_id: Some(repo_id), signal: ChangeSignal::Run { run_id, .. } } = change {
        let (repo_id, run_id) = (store::id(repo_id), store::id(run_id));
        let approval = store::of_run(&state.database, repo_id, run_id).await;
        if let Some(row) = approval.map_err(|error| failed(&error))? {
            approvals::announce(state, &row).await;
        }
    }
    Ok(())
}

fn is_signed(secret: &str, body: &[u8], signature: &[u8]) -> bool {
    // An empty secret would let everyone in.
    if secret.is_empty() {
        return false;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any length works");
    mac.update(body);
    // Takes the same time wherever the difference is.
    mac.verify_slice(signature).is_ok()
}

/// What a webhook means for open pages, or none if nothing on them can change.
fn change(event: &str, body: &[u8]) -> serde_json::Result<Option<Change>> {
    #[derive(Deserialize)]
    struct Owner {
        login: Name,
    }
    #[derive(Deserialize)]
    struct Repository {
        id: u64,
        name: Name,
        owner: Owner,
    }
    #[derive(Deserialize)]
    struct WorkflowRun {
        id: u64,
    }
    #[derive(Deserialize)]
    struct WorkflowJob {
        id: u64,
        run_id: u64,
    }
    #[derive(Deserialize)]
    struct Deployment {
        environment: String,
    }
    /// Each kind of event has some of these.
    #[derive(Deserialize)]
    struct Payload<T> {
        repository: Repository,
        #[serde(flatten)]
        subject: T,
    }
    #[derive(Deserialize)]
    struct RunSubject {
        workflow_run: WorkflowRun,
    }
    #[derive(Deserialize)]
    struct JobSubject {
        workflow_job: WorkflowJob,
    }
    #[derive(Deserialize)]
    struct DeploymentSubject {
        deployment: Deployment,
    }
    #[derive(Deserialize)]
    struct RepositoryEvent {
        action: String,
        #[serde(default)]
        changes: Map<String, Value>,
    }

    fn read<T: DeserializeOwned>(body: &[u8]) -> serde_json::Result<(u64, RepoRef, T)> {
        let Payload { repository, subject } = serde_json::from_slice(body)?;
        let repo = RepoRef { owner: repository.owner.login, name: repository.name };
        Ok((repository.id, repo, subject))
    }

    let (repo_id, signal) = match event {
        "workflow_run" => {
            let (id, repo, RunSubject { workflow_run }) = read(body)?;
            (id, ChangeSignal::Run { repo, run_id: workflow_run.id })
        }
        "workflow_job" => {
            let (id, repo, JobSubject { workflow_job: job }) = read(body)?;
            (id, ChangeSignal::Job { repo, run_id: job.run_id, job_id: job.id })
        }
        "deployment" | "deployment_status" => {
            let (id, repo, DeploymentSubject { deployment }) = read(body)?;
            (id, ChangeSignal::Deployment { repo, environment: deployment.environment })
        }
        // GitHub sends these to every app.
        "installation" | "installation_repositories" => {
            return Ok(Some(Change::for_everyone(ChangeSignal::Access)));
        }
        "repository" => {
            let RepositoryEvent { action, changes } = serde_json::from_slice(body)?;
            // A new description changes nothing for us, but a new name or a private repo does.
            let matters = action != "edited" || changes.contains_key("default_branch");
            return Ok(matters.then(|| Change::for_everyone(ChangeSignal::Access)));
        }
        _ => return Ok(None),
    };
    Ok(Some(Change { repo_id: Some(repo_id), signal }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signatures_are_checked_like_github_describes() {
        // The example from GitHub's documentation.
        let signature = "757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        let signature = hex::decode(signature).unwrap();
        let secret = "It's a Secret to Everybody";
        assert!(is_signed(secret, b"Hello, World!", &signature));
        assert!(!is_signed(secret, b"Hello, World?", &signature));
        assert!(!is_signed("another", b"Hello, World!", &signature));
        assert!(!is_signed(secret, b"Hello, World!", &signature[..31]));
        assert!(!is_signed(secret, b"Hello, World!", b""));

        let mut empty = Hmac::<Sha256>::new_from_slice(b"").unwrap();
        empty.update(b"x");
        assert!(!is_signed("", b"x", &empty.finalize().into_bytes()));
    }

    #[test]
    fn webhooks_become_signals() {
        let signal = |event: &str, mut payload: Value| {
            payload["repository"] =
                json!({ "id": 5, "name": "web", "owner": { "login": "acme" }, "private": true });
            let change = change(event, payload.to_string().as_bytes()).unwrap()?;
            Some((change.repo_id, serde_json::to_value(change.signal).unwrap()))
        };
        let repo = json!({ "owner": "acme", "name": "web" });
        let deployment = json!({ "type": "deployment", "repo": repo, "environment": "eu/prod" });
        assert_eq!(
            signal("workflow_run", json!({ "action": "completed", "workflow_run": { "id": 7 } })),
            Some((Some(5), json!({ "type": "run", "repo": repo, "runId": 7 })))
        );
        assert_eq!(
            signal("workflow_job", json!({ "workflow_job": { "id": 8, "run_id": 7 } })),
            Some((Some(5), json!({ "type": "job", "repo": repo, "runId": 7, "jobId": 8 })))
        );
        for event in ["deployment", "deployment_status"] {
            let payload = json!({ "deployment": { "environment": "eu/prod" } });
            assert_eq!(signal(event, payload), Some((Some(5), deployment.clone())));
        }
        let access = Some((None, json!({ "type": "access" })));
        assert_eq!(signal("installation_repositories", json!({ "action": "added" })), access);
        assert_eq!(signal("repository", json!({ "action": "privatized" })), access);
        let edited = |changed: &str| json!({ "action": "edited", "changes": { changed: {} } });
        assert_eq!(signal("repository", edited("default_branch")), access);
        assert_eq!(signal("repository", edited("description")), None);
        assert_eq!(signal("ping", json!({})), None);
        assert!(change("workflow_run", b"{}").is_err());
    }
}
