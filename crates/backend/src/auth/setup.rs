//! Leads the operator through registering the GitHub App and installing it.
//!
//! There is nothing to sign in with yet, so the operator proves who they are with a code from the
//! backend's log. That the organization owns the app is not proof enough, because on GitHub people
//! can transfer an app to someone else and may keep its keys.

use super::{
    pages::{Problem, layout, organization_settings},
    trips::{self, Trip},
};
use crate::{
    AppState,
    config::Settings,
    error::{ApiError, ErrorCode},
    extract::Query,
    github::{Auth, GitHubError},
    github_app::{GitHubApp, Registration},
};
use axum::{
    extract::State,
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use maud::html;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// What the app may do. The design explains each one.
const PERMISSIONS: [(&str, &str); 6] = [
    ("actions", "write"),
    ("contents", "read"),
    ("deployments", "read"),
    ("members", "read"),
    ("metadata", "read"),
    ("pull_requests", "read"),
];
const EVENTS: [&str; 5] =
    ["workflow_run", "workflow_job", "deployment", "deployment_status", "repository"];

/// GitHub's limit for the name of an app.
const LONGEST_NAME: usize = 34;

/// The code comes from the key, so every copy of the backend knows the same one. It does nothing
/// once there is an app.
pub fn setup_code(settings: &Settings) -> String {
    let hash = Sha256::new().chain_update("setup code").chain_update(settings.encryption_key);
    URL_SAFE_NO_PAD.encode(&hash.finalize()[..16])
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupQuery {
    #[serde(default)]
    setup_code: String,
}

/// Shows the step that comes next.
pub async fn page(
    State(state): State<AppState>,
    jar: CookieJar,
    query: Query<SetupQuery>,
) -> Result<Response, Problem> {
    let Some(mut app) = GitHubApp::load(&state).await? else {
        // Hashed, so that the time this takes says nothing about the right code.
        let hash = |code: &str| Sha256::digest(code);
        if hash(&query.0.setup_code) != hash(&setup_code(&state.settings)) {
            return Err(not_set_up());
        }
        return Ok(register_page(&state, jar).into_response());
    };
    if app.installed || is_installed(&state, &mut app).await? {
        return Ok(done_page(&app).into_response());
    }
    Ok(install_page(&state, &app).into_response())
}

fn not_set_up() -> Problem {
    Problem::new(
        StatusCode::FORBIDDEN,
        "This is not set up yet",
        html! {
            p { "Do you run this app? Then look in the log of the backend. It has a link that starts the setup." }
            p { "If you don't, please ask the person who does." }
        },
    )
}

async fn is_installed(state: &AppState, app: &mut GitHubApp) -> Result<bool, Problem> {
    app.check_installed(state).await.map_err(|error| {
        // GitHub does not know the app's own token.
        if !matches!(error.code, ErrorCode::NotSignedIn | ErrorCode::NotFound) {
            return error.into();
        }
        Problem::new(
            StatusCode::BAD_GATEWAY,
            "The GitHub App is gone",
            html! {
                p { "GitHub does not know the app " strong { (app.slug) } " any more." }
                p {
                    "If someone deleted it, run " code { "backend forget-app" }
                    " where the backend runs and start the backend again. Its log then has a link "
                    "to register a new one."
                }
            },
        )
    })
}

fn register_page(state: &AppState, jar: CookieJar) -> (CookieJar, Html<String>) {
    let organization = &*state.settings.organization;
    let (jar, id) = trips::start(state, jar, Trip::Register);
    let action = format!("{}?state={id}", organization_settings(state, "apps/new"));
    let page = layout(
        "Set up: register the GitHub App",
        html! {
            p {
                "This app works through a GitHub App of your own, which belongs to "
                strong { (organization) } "."
            }
            p {
                "The button opens GitHub with everything filled in. You need to be an owner of the "
                "organization. Confirm there, and you come back here."
            }
            form method="post" action=(action) {
                input type="hidden" name="manifest" value=(manifest(state));
                button { "Register the app on GitHub" }
            }
            p { "It can:" }
            ul {
                li { "See workflow runs, and start, re-run and cancel them" }
                li { "Read code, to build forms from workflow files" }
                li { "Read deployments" }
                li { "Read who is in which team" }
            }
            p { "Nobody can do more through it than they can on GitHub." }
        },
    );
    (jar, page)
}

fn manifest(state: &AppState) -> Value {
    let settings = &state.settings;
    let address = |path: &str| settings.public_url.join(path).expect("a plain path").to_string();
    let name: String = format!("{} Custom UI", &*settings.organization);
    json!({
        "name": name.chars().take(LONGEST_NAME).collect::<String>(),
        "url": settings.public_url,
        "hook_attributes": match &settings.webhook_url {
            Some(url) => json!({ "url": url, "active": true }),
            // GitHub wants an address here even when it does not use it.
            None => json!({ "url": "https://example.com/unused", "active": false }),
        },
        "redirect_url": address("/auth/setup/created"),
        "callback_urls": [address("/auth/callback")],
        "setup_url": address("/auth/setup"),
        "public": false,
        "default_permissions": serde_json::Map::from_iter(
            PERMISSIONS.map(|(name, level)| (name.to_owned(), json!(level))),
        ),
        "default_events": EVENTS,
    })
}

#[derive(Deserialize)]
pub struct CreatedQuery {
    code: Option<String>,
    #[serde(default)]
    state: String,
}

/// Receives the browser after GitHub registered the app, and fetches the app's credentials.
pub async fn created(
    State(state): State<AppState>,
    jar: CookieJar,
    query: Query<CreatedQuery>,
) -> (CookieJar, Result<Redirect, Problem>) {
    let Query(CreatedQuery { code, state: id }) = query;
    let (jar, trip) = trips::finish(&state, jar, &id);
    let code = code.filter(|_| matches!(trip, Some(Trip::Register)));
    let result = match code {
        Some(code) => register(&state, &code).await,
        None => Err(unused_app(
            &state,
            StatusCode::BAD_REQUEST,
            html! { "This browser did not start here, or it took too long." },
        )),
    };
    (jar, result.map(|()| Redirect::to("/auth/setup")))
}

async fn register(state: &AppState, code: &str) -> Result<(), Problem> {
    let new = convert(state, code).await.map_err(|error| {
        let status = error.code.status();
        unused_app(
            state,
            status,
            html! { "GitHub did not give out the app's keys: " (error.message) "." },
        )
    })?;
    let organization = &*state.settings.organization;
    if !new.owner.login.eq_ignore_ascii_case(organization) {
        let reason = html! { "The app has to belong to " strong { (organization) } "." };
        return Err(unused_app(state, StatusCode::FORBIDDEN, reason));
    }
    if !GitHubApp::save(state, &new).await? {
        let reason = html! { "Someone else finished this step first, and their app is in use." };
        return Err(unused_app(state, StatusCode::CONFLICT, reason));
    }
    tracing::info!(app = new.slug, "registered the GitHub App");
    Ok(())
}

/// GitHub has registered an app by now, but we have no keys for it or do not want it.
fn unused_app(state: &AppState, status: StatusCode, reason: maud::Html) -> Problem {
    Problem::new(
        status,
        "The new app was not saved",
        html! {
            p { (reason) }
            p {
                "If you just registered an app, "
                a href=(organization_settings(state, "apps")) { "delete it on GitHub" }
                ". Then open the setup link from the backend's log again."
            }
        },
    )
}

async fn convert(state: &AppState, code: &str) -> Result<Registration, ApiError> {
    let code: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
    let path = format!("/app-manifests/{code}/conversions");
    let response = state.github.send(Auth::Nobody, Method::POST, &path, None).await?;
    Ok(response.json().await.map_err(GitHubError::from)?)
}

fn install_page(state: &AppState, app: &GitHubApp) -> Html<String> {
    let install = format!("{}/apps/{}/installations/new", state.github.urls.web, app.slug);
    layout(
        "Set up: install the GitHub App",
        html! {
            p {
                "The app " strong { (app.slug) } " is registered. Now an owner of "
                strong { (app.organization) }
                " has to install it, and choose the repos that people can use here."
            }
            p { a.button href=(install) { "Install the app on GitHub" } }
            p { a href="/auth/setup" { "I have installed it" } }
        },
    )
}

fn done_page(app: &GitHubApp) -> Html<String> {
    layout(
        "Set up: done",
        html! {
            p { "The app " strong { (app.slug) } " is installed on " strong { (app.organization) } "." }
            p { a.button href="/auth/sign-in" { "Sign in with GitHub" } }
        },
    )
}
