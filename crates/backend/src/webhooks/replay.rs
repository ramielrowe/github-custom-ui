//! Asks GitHub to send failed webhooks again, because GitHub does not do that by itself.
//!
//! This is for webhooks that got lost while the backend was running. After it was down, every page
//! connects again and loads everything anyway. So it does not matter much if a copy of the backend
//! stops in the middle of this.

use crate::{
    AppState,
    github::{Auth, GitHubError, next_page},
    github_app::GitHubApp,
};
use anyhow::Context;
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashMap, time::Duration};

const CHECK_EVERY: TimeDelta = TimeDelta::minutes(5);

/// GitHub waits 10 seconds for an answer, and lists the webhook only then.
const SETTLED_AFTER: TimeDelta = TimeDelta::minutes(1);

/// Older failures are left alone, because pages have loaded their data again since.
const OLDEST: TimeDelta = TimeDelta::hours(1);

/// How often GitHub sends one webhook in all.
const MOST_ATTEMPTS: usize = 4;

/// Runs for as long as the backend does.
pub async fn keep_replaying(state: AppState) {
    let mut address_is_current = false;
    loop {
        if !address_is_current {
            match update_address(&state).await {
                Ok(()) => address_is_current = true,
                Err(error) => tracing::warn!("could not check the address for webhooks: {error:#}"),
            }
        }
        if let Err(error) = replay_failed(&state, Utc::now()).await {
            tracing::warn!("could not replay failed webhooks: {error:#}");
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

/// Gives the app and a token for it, unless GitHub sends no webhooks here.
async fn app_with_webhooks(state: &AppState) -> anyhow::Result<Option<(GitHubApp, String)>> {
    let app = GitHubApp::load(state).await?;
    let app =
        app.filter(|app| app.webhook_secret.is_some() && state.settings.webhook_url.is_some());
    app.map(|app| app.sign_token().map(|token| (app, token)).context("the app's key")).transpose()
}

/// Tells GitHub when `WEBHOOK_URL` is not what it was at registration.
pub async fn update_address(state: &AppState) -> anyhow::Result<()> {
    #[derive(Deserialize)]
    struct Hook {
        url: Option<String>,
    }
    const PATH: &str = "/app/hook/config";
    let Some((app, token)) = app_with_webhooks(state).await? else { return Ok(()) };
    let auth = Auth::Bearer(&token);
    let wanted = state.settings.webhook_url.as_ref().map(|url| url.as_str());
    let hook: Hook = state.github.get(auth, PATH).await?;
    if hook.url.as_deref() == wanted {
        return Ok(());
    }
    let change = json!({ "url": wanted, "content_type": "json", "secret": app.webhook_secret });
    state.github.send(auth, Method::PATCH, PATH, Some(&change)).await?;
    tracing::info!("told GitHub the new address for webhooks");
    Ok(())
}

/// One attempt to send a webhook. All attempts for the same webhook have the same `guid`.
#[derive(Deserialize)]
struct Delivery {
    id: u64,
    guid: String,
    delivered_at: DateTime<Utc>,
}

/// Does nothing if some copy of the backend did this in the last minutes.
pub async fn replay_failed(state: &AppState, now: DateTime<Utc>) -> anyhow::Result<()> {
    let Some((app, token)) = app_with_webhooks(state).await? else { return Ok(()) };
    let until = now - SETTLED_AFTER;
    let Some(since) = claim(&state.database, &app, until).await? else { return Ok(()) };
    let since = since.max(until - OLDEST);

    let (done_until, result) = match failures(state, &token, until - OLDEST * 2).await {
        Ok(failures) => replay(state, &token, failures, since, until).await,
        Err(error) => (since, Err(error)),
    };
    if result.is_err() {
        // The next check goes on from here.
        sqlx::query("update github_app set webhooks_checked_at = $2 where id = $1")
            .bind(app.id)
            .bind(done_until)
            .execute(&state.database)
            .await?;
    }
    Ok(result?)
}

/// Lets only one copy of the backend do the work. Gives the time up to which it was done before.
async fn claim(
    database: &PgPool,
    app: &GitHubApp,
    until: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar(
        "with before as (select id, webhooks_checked_at from github_app where id = $1 for update)
         update github_app set webhooks_checked_at = $2 from before
         where github_app.id = before.id and before.webhooks_checked_at <= $3
         returning before.webhooks_checked_at",
    )
    .bind(app.id)
    .bind(until)
    .bind(until - CHECK_EVERY)
    .fetch_optional(database)
    .await
}

/// The failed attempts since then, oldest first.
async fn failures(
    state: &AppState,
    token: &str,
    since: DateTime<Utc>,
) -> Result<Vec<Delivery>, GitHubError> {
    let mut failures: Vec<Delivery> = Vec::new();
    let mut next = Some("status=failure&per_page=100".to_owned());
    while let Some(query) = next {
        let path = format!("/app/hook/deliveries?{query}");
        let response = state.github.send(Auth::Bearer(token), Method::GET, &path, None).await?;
        next = next_page(response.headers());
        failures.extend(response.json::<Vec<Delivery>>().await?);
        // GitHub gives the newest first.
        if failures.last().is_some_and(|oldest| oldest.delivered_at < since) {
            break;
        }
    }
    failures.reverse();
    Ok(failures)
}

/// Each failed attempt leads to one more, until there were too many. Gives the time up to which it
/// is done.
async fn replay(
    state: &AppState,
    token: &str,
    failures: Vec<Delivery>,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> (DateTime<Utc>, Result<(), GitHubError>) {
    let mut attempts: HashMap<&str, usize> = HashMap::new();
    let (mut replayed, mut given_up) = (0, 0);
    for Delivery { id, guid, delivered_at } in &failures {
        let attempts = attempts.entry(guid).or_default();
        *attempts += 1;
        if *delivered_at <= since || *delivered_at > until {
            continue;
        }
        if *attempts >= MOST_ATTEMPTS {
            given_up += 1;
            continue;
        }
        let path = format!("/app/hook/deliveries/{id}/attempts");
        match state.github.send(Auth::Bearer(token), Method::POST, &path, None::<&Value>).await {
            Ok(_) => replayed += 1,
            // GitHub does not have this one any more.
            Err(GitHubError::Refused { .. }) => given_up += 1,
            Err(error) => return (*delivered_at - TimeDelta::milliseconds(1), Err(error)),
        }
    }
    if replayed + given_up > 0 {
        tracing::warn!(replayed, given_up, "GitHub could not deliver some webhooks");
    }
    (until, Ok(()))
}
