//! Leads the operator through registering the GitHub App and installing it.
//!
//! Anyone can open these pages, and they need no sign-in, because there is nothing to sign in with
//! yet. That is safe: GitHub lets only the organization's owners register an app there, and we
//! accept only an app that the organization owns.

use super::{
    pages::{Problem, layout, organization_settings},
    trips::{self, Trip},
};
use crate::{
    AppState,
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
use maud::html;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

/// What the app may do. The design explains each one.
const PERMISSIONS: [(&str, &str); 4] =
    [("actions", "write"), ("contents", "read"), ("deployments", "read"), ("members", "read")];
const EVENTS: [&str; 4] = ["workflow_run", "workflow_job", "deployment", "deployment_status"];

/// GitHub's limit for the name of an app.
const LONGEST_NAME: usize = 34;

/// Shows the step that comes next.
pub async fn page(State(state): State<AppState>, jar: CookieJar) -> Result<Response, Problem> {
    let Some(mut app) = GitHubApp::load(&state).await? else {
        return Ok(register_page(&state, jar).into_response());
    };
    if app.installed || is_installed(&state, &mut app).await? {
        return Ok(done_page(&app).into_response());
    }
    Ok(install_page(&state, &app).into_response())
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
                    " where the backend runs, then open this page again to register a new one."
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
) -> Result<(CookieJar, Redirect), Problem> {
    let Query(CreatedQuery { code, state: id }) = query;
    let (jar, trip) = trips::finish(&state, jar, &id);
    let (Some(code), Some(Trip::Register)) = (code, trip) else {
        return Err(Problem::lost("/auth/setup"));
    };
    let new = convert(&state, &code).await?;

    let organization = &*state.settings.organization;
    if !new.owner.login.eq_ignore_ascii_case(organization) {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "That app belongs to someone else",
            html! { p { "The app has to belong to " strong { (organization) } "." } },
        ));
    }
    if !GitHubApp::save(&state, &new).await? {
        let settings = organization_settings(&state, &format!("apps/{}/advanced", new.slug));
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "There already is an app",
            html! {
                p { "Someone else finished this step first, and their app is in use." }
                p {
                    a href=(settings) { "Delete " (new.slug) " on GitHub" }
                    ", then " a href="/auth/setup" { "go on with the setup" } "."
                }
            },
        ));
    }
    tracing::info!(app = new.slug, "registered the GitHub App");
    Ok((jar, Redirect::to("/auth/setup")))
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
