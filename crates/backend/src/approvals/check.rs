//! Tells a deploy job whether its run was approved. The job sends the token that GitHub gave it.
//!
//! This is what makes an approval count, so anything unexpected is a no.

use super::{announce, rules::same_environment, store};
use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorCode},
    oidc::{self, Claims},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, header::AUTHORIZATION},
};
use chrono::{TimeDelta, Utc};
use serde::Serialize;

#[derive(Serialize)]
pub struct Approved {
    /// The commit to deploy. It can be an older one than the run's own.
    pub sha: String,
}

/// The job asks again after `conflict`, `github_unavailable` and `internal`, and gives up after
/// anything else.
pub async fn check(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Approved>> {
    let token = headers.get(AUTHORIZATION).and_then(|value| value.to_str().ok());
    let token = token.and_then(|value| value.strip_prefix("Bearer "));
    let token = token.ok_or_else(|| {
        ApiError::new(ErrorCode::NotSignedIn, "Send the job's token as a bearer token")
    })?;
    let claims = oidc::verify(&state.signing_keys, &state.github, &state.settings, token).await?;
    let result = decide(&state, &claims).await;
    if let Err(refused) = &result {
        let Claims { repository, run_id, .. } = &claims;
        tracing::info!(repository, run_id, reason = refused.message, "a deployment was refused");
    }
    result.map(|sha| Json(Approved { sha }))
}

fn refuse<T>(reason: &str) -> ApiResult<T> {
    Err(ApiError::new(ErrorCode::Forbidden, reason))
}

async fn decide(state: &AppState, claims: &Claims) -> ApiResult<String> {
    let database = &state.database;
    if claims.run_attempt != "1" {
        return refuse("A re-run needs a new approval");
    }
    let (Ok(repo_id), Ok(run_id)) = (claims.repository_id.parse(), claims.run_id.parse()) else {
        return refuse("The token has no run in it");
    };
    let environment = claims.environment.as_deref().unwrap_or_default();
    let Some(row) = store::of_run(database, repo_id, run_id).await? else {
        // GitHub can start the job before its answer with the run's ID reaches us.
        if store::is_starting(database, repo_id, environment).await? {
            let message = "An approval is still being recorded. Try again";
            return Err(ApiError::new(ErrorCode::Conflict, message));
        }
        return refuse("No approval exists for this run");
    };
    let workflow = claims.workflow_ref.strip_prefix(&format!("{}/", claims.repository));
    let approved = row.workflow.as_ref().zip(row.branch.as_ref());
    let approved = approved.map(|(path, branch)| (path, format!("refs/heads/{branch}")));
    let fits = approved.is_some_and(|(path, branch)| {
        claims.r#ref == branch
            && claims.event_name == "workflow_dispatch"
            && workflow == Some(&format!("{path}@{branch}"))
    });
    if !fits {
        return refuse("This is not the workflow that was approved");
    }
    if !same_environment(environment, &row.environment) {
        return refuse("The job does not use the environment that was approved");
    }
    let approved_long_ago = row.state == "approved"
        && row.decided_at.is_some_and(|at| Utc::now() - at > TimeDelta::days(1));
    if store::use_up(database, row.id, &claims.jti).await? {
        announce(state, &row).await;
        return Ok(row.sha);
    }
    // The same step asks again when our answer did not reach it.
    let row = store::find(database, row.id).await?;
    let again = row
        .filter(|row| row.state == "deploying" && row.checked_with.as_ref() == Some(&claims.jti));
    match again {
        Some(row) => Ok(row.sha),
        None if approved_long_ago => refuse("This approval is more than a day old"),
        None => refuse("This approval was already used"),
    }
}
