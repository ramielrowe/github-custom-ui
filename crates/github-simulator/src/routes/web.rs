//! The pages of github.com that people pass through, and the addresses outside the API.

use super::{Answer, Failure};
use crate::{
    Simulator,
    apps::{AppInput, permission_for},
    state::{
        App, Conclusion, Grant, ManifestCode, SignInCode, State as GitHub, Status, random_hex,
    },
};
use axum::{
    Form, Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{
        HeaderMap, StatusCode,
        header::{ACCEPT, CONTENT_RANGE, CONTENT_TYPE, RANGE},
    },
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::{Url, form_urlencoded};

pub fn router() -> Router<Simulator> {
    Router::new()
        .route("/login/oauth/authorize", get(authorize))
        .route("/login/oauth/access_token", post(access_token))
        .route("/organizations/{org}/settings/apps/new", post(register_app))
        .route("/apps/{slug}/installations/new", get(install_app))
        .route("/simulated-logs/{job}", get(log_file))
        .route("/simulated-artifacts/{artifact}", get(artifact_file))
        .route("/{picture}", get(avatar))
        .route("/oidc/.well-known/jwks", get(oidc_keys))
        .route("/oidc/.well-known/openid-configuration", get(oidc_configuration))
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|char| match char {
            '&' | '<' | '>' | '"' | '\'' => format!("&#{};", char as u32),
            _ => char.to_string(),
        })
        .collect()
}

fn with_query(url: &str, pairs: &[(&str, &str)]) -> Answer<String> {
    let mut url =
        Url::parse(url).map_err(|_| Failure::unprocessable(format!("{url} is not an address")))?;
    url.query_pairs_mut().extend_pairs(pairs);
    Ok(url.into())
}

#[derive(Deserialize)]
struct Authorize {
    client_id: String,
    redirect_uri: Option<String>,
    #[serde(default)]
    state: String,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    /// Not on GitHub: picks who signs in, instead of asking on the page.
    simulated_user: Option<String>,
}

async fn authorize(
    State(simulator): State<Simulator>,
    Query(query): Query<Authorize>,
) -> Answer<Response> {
    simulator.with(|state| {
        let app = state.apps.values().find(|app| app.client_id == query.client_id);
        let app = app.ok_or_else(Failure::not_found)?;
        let registered = app.callback_urls.first().ok_or_else(Failure::not_found)?;
        let redirect_uri = query.redirect_uri.as_ref().unwrap_or(registered).clone();
        // Apps that use wildcards are not covered.
        if !app.callback_urls.contains(&redirect_uri) {
            let error = [("error", "redirect_uri_mismatch"), ("state", &query.state)];
            return Ok(Redirect::to(&with_query(registered, &error)?).into_response());
        }
        if query.code_challenge.is_some() && query.code_challenge_method.as_deref() != Some("S256")
        {
            return Err(Failure::unprocessable("Only the S256 code challenge method is supported"));
        }
        let Some(login) = query.simulated_user else {
            return Ok(Html(choose_user_page(state, app, &query, &redirect_uri)).into_response());
        };
        let login = state.users.get(&login).ok_or_else(Failure::not_found)?.login.clone();
        let code = random_hex(20);
        let sign_in = SignInCode {
            app: app.id,
            login,
            redirect_uri: redirect_uri.clone(),
            challenge: query.code_challenge,
            expires_at: state.now() + TimeDelta::minutes(10),
        };
        state.sign_in_codes.insert(code.clone(), sign_in);
        Ok(Redirect::to(&with_query(&redirect_uri, &[("code", &code), ("state", &query.state)])?)
            .into_response())
    })
}

fn choose_user_page(state: &GitHub, app: &App, query: &Authorize, redirect_uri: &str) -> String {
    let links = state.users.keys().map(|login| {
        let mut target = form_urlencoded::Serializer::new(String::new());
        target.append_pair("client_id", &query.client_id);
        target.append_pair("redirect_uri", redirect_uri);
        target.append_pair("state", &query.state);
        if let Some(challenge) = &query.code_challenge {
            target
                .append_pair("code_challenge", challenge)
                .append_pair("code_challenge_method", "S256");
        }
        target.append_pair("simulated_user", login);
        format!("<li><a href=\"?{}\">{}</a></li>", escape(&target.finish()), escape(login))
    });
    format!(
        "<!doctype html><title>Simulated GitHub</title><h1>Simulated GitHub</h1>\
         <p>Sign in to {} as:</p><ul>{}</ul>",
        escape(&app.name),
        links.collect::<String>()
    )
}

#[derive(Deserialize)]
struct TokenRequest {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    grant_type: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
}

/// Swaps a code or a refresh token for new tokens. GitHub answers 200 even for errors.
async fn access_token(
    State(simulator): State<Simulator>,
    headers: HeaderMap,
    body: Bytes,
) -> Answer<Response> {
    let has = |name, wanted| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains(wanted))
    };
    let input: Option<TokenRequest> = if has(CONTENT_TYPE, "json") {
        serde_json::from_slice(&body).ok()
    } else {
        let pairs: serde_json::Map<_, _> = form_urlencoded::parse(&body)
            .map(|(name, value)| (name.into_owned(), Value::String(value.into_owned())))
            .collect();
        serde_json::from_value(Value::Object(pairs)).ok()
    };
    let input =
        input.ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, "Problems parsing the body"))?;

    let answer = simulator.with(|state| match state.exchange(&input) {
        Ok(grant) => json!({
            "access_token": grant.access_token,
            "expires_in": 28_800,
            "refresh_token": grant.refresh_token,
            "refresh_token_expires_in": 15_897_600,
            "scope": "",
            "token_type": "bearer",
        }),
        Err(code) => json!({
            "error": code,
            "error_description": format!("The simulated GitHub refused: {code}"),
            "error_uri": "https://docs.github.com/apps",
        }),
    });
    if has(ACCEPT, "json") {
        return Ok(Json(answer).into_response());
    }
    let mut form = form_urlencoded::Serializer::new(String::new());
    for (name, value) in answer.as_object().expect("an object") {
        form.append_pair(name, &value.as_str().map_or_else(|| value.to_string(), str::to_owned));
    }
    Ok(([(CONTENT_TYPE, "application/x-www-form-urlencoded; charset=utf-8")], form.finish())
        .into_response())
}

impl GitHub {
    fn exchange(&mut self, input: &TokenRequest) -> Result<Grant, &'static str> {
        let app = self
            .apps
            .values()
            .find(|app| {
                app.client_id == input.client_id && app.client_secret == input.client_secret
            })
            .ok_or("incorrect_client_credentials")?
            .id;
        match input.grant_type.as_deref() {
            Some("refresh_token") => {
                let token = input.refresh_token.as_deref().unwrap_or_default();
                let now = self.now();
                let index = self.grants.iter().position(|grant| {
                    grant.app == app
                        && grant.refresh_token == token
                        && grant.refresh_expires_at > now
                });
                // Both old tokens stop working.
                let old = self.grants.remove(index.ok_or("bad_refresh_token")?);
                Ok(self.grant(app, old.login))
            }
            None | Some("authorization_code") => {
                let code = self.sign_in_codes.remove(input.code.as_deref().unwrap_or_default());
                let code = code.filter(|code| code.app == app && code.expires_at > self.now());
                let code = code.ok_or("bad_verification_code")?;
                if input.redirect_uri.as_ref().is_some_and(|uri| *uri != code.redirect_uri) {
                    return Err("redirect_uri_mismatch");
                }
                if let Some(challenge) = code.challenge {
                    let verifier = input.code_verifier.as_deref().unwrap_or_default();
                    if URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)) != challenge {
                        return Err("bad_verification_code");
                    }
                }
                Ok(self.grant(app, code.login))
            }
            Some(_) => Err("unsupported_grant_type"),
        }
    }
}

#[derive(Deserialize)]
struct StateQuery {
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct ManifestForm {
    manifest: String,
}

/// Registers an app from a manifest. On GitHub, a person confirms this on a page first.
async fn register_app(
    State(simulator): State<Simulator>,
    Path(org): Path<String>,
    Query(query): Query<StateQuery>,
    Form(form): Form<ManifestForm>,
) -> Answer<Redirect> {
    let manifest: AppInput = serde_json::from_str(&form.manifest)
        .map_err(|error| Failure::unprocessable(format!("The manifest is not valid: {error}")))?;
    let redirect_url =
        manifest.redirect_url.clone().ok_or_else(|| Failure::unprocessable("No redirect_url"))?;
    if manifest.name.is_empty() || manifest.url.is_empty() {
        return Err(Failure::unprocessable("The manifest needs a name and a url"));
    }
    for event in &manifest.default_events {
        let needed = permission_for(event);
        if needed.is_some_and(|needed| !manifest.default_permissions.contains_key(needed)) {
            return Err(Failure::unprocessable(format!("The event {event} needs a permission")));
        }
    }
    simulator.with(|state| {
        if !org.eq_ignore_ascii_case(&state.org.login) {
            return Err(Failure::not_found());
        }
        let app = state.add_app(manifest);
        let code = random_hex(40);
        let expires_at = state.now() + TimeDelta::hours(1);
        state.manifest_codes.insert(code.clone(), ManifestCode { app, expires_at });
        Ok(Redirect::to(&with_query(&redirect_url, &[("code", &code), ("state", &query.state)])?))
    })
}

/// Installs the app on every repo. On GitHub, a person picks the repos on a page first.
async fn install_app(
    State(simulator): State<Simulator>,
    Path(slug): Path<String>,
    Query(query): Query<StateQuery>,
) -> Answer<Response> {
    simulator.with(|state| {
        let app =
            state.apps.values().find(|app| app.slug == slug).ok_or_else(Failure::not_found)?;
        let (app, setup_url) = (app.id, app.setup_url.clone());
        let by = state.users.keys().next().ok_or_else(Failure::not_found)?.clone();
        state.install(app, &by, None);
        let id =
            state.apps[&app].installation.as_ref().expect("it was just installed").id.to_string();
        let Some(setup_url) = setup_url else { return Ok(Html("Installed").into_response()) };
        let pairs = [
            ("installation_id", id.as_str()),
            ("setup_action", "install"),
            ("state", &query.state),
        ];
        Ok(Redirect::to(&with_query(&setup_url, &pairs)?).into_response())
    })
}

#[derive(Deserialize)]
struct DownloadQuery {
    expires: i64,
}

/// GitHub keeps artifacts in a storage service, which can send parts of them. All of this was seen on
/// the real one, also that it ignores a range that counts from the end.
async fn artifact_file(
    State(simulator): State<Simulator>,
    Path(id): Path<u64>,
    Query(query): Query<DownloadQuery>,
    headers: HeaderMap,
) -> Answer<Response> {
    simulator.with(|state| {
        if query.expires < state.now().timestamp() {
            return Err(Failure::new(StatusCode::FORBIDDEN, "The address has expired"));
        }
        let mut artifacts = state.repos.values_mut().flat_map(|repo| &mut repo.artifacts);
        let artifact = artifacts.find(|each| each.id == id).ok_or_else(Failure::not_found)?;
        let size = artifact.content.len();
        let range = headers.get(RANGE).and_then(|range| {
            let (start, end) = range.to_str().ok()?.strip_prefix("bytes=")?.split_once('-')?;
            let start: usize = start.parse().ok()?;
            Some((start, end.parse().map_or(size, |end: usize| size.min(end + 1))))
        });
        let kind = match artifact.name.rsplit_once('.') {
            _ if artifact.zipped => "application/zip",
            Some((_, "json")) => "application/json",
            Some((_, "html")) => "text/html",
            _ => "application/octet-stream",
        };
        let Some((start, end)) = range else {
            artifact.sent += size;
            return Ok(([(CONTENT_TYPE, kind)], artifact.content.clone()).into_response());
        };
        if start >= size {
            let message = "The range specified is invalid for the current size of the resource.";
            return Err(Failure::new(StatusCode::RANGE_NOT_SATISFIABLE, message));
        }
        if artifact.breaks && start > 0 {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "The server is busy."));
        }
        artifact.sent += end - start;
        let range = format!("bytes {start}-{}/{size}", end - 1);
        let headers = [(CONTENT_TYPE, kind.to_owned()), (CONTENT_RANGE, range)];
        let part = artifact.content.slice(start..end);
        Ok((StatusCode::PARTIAL_CONTENT, headers, part).into_response())
    })
}

/// A job's log, for a minute after the API gave out the address.
async fn log_file(
    State(simulator): State<Simulator>,
    Path(job): Path<u64>,
    Query(query): Query<DownloadQuery>,
) -> Answer<String> {
    simulator.with(|state| {
        if query.expires < state.now().timestamp() {
            return Err(Failure::new(StatusCode::FORBIDDEN, "The address has expired"));
        }
        let mut jobs =
            state.runs.values().flat_map(|run| &run.attempts).flat_map(|attempt| &attempt.jobs);
        let job = jobs.find(|each| each.id == job && each.status == Status::Completed);
        let steps = job.ok_or_else(Failure::not_found)?.steps.iter();
        let mut log = String::new();
        for step in steps {
            let Some(started) = step.started_at else { continue };
            let mut line = |at: DateTime<Utc>, text: &str| {
                // GitHub gives seven digits after the seconds.
                log += &format!("{}0Z {text}\n", at.format("%Y-%m-%dT%H:%M:%S%.6f"));
            };
            line(started, &format!("##[group]{}", step.name));
            line(started, "shell: /usr/bin/bash -e {0}");
            line(started, "##[endgroup]");
            if step.conclusion == Some(Conclusion::Failure) {
                let ended = step.completed_at.unwrap_or(started);
                line(ended, "##[error]Process completed with exit code 1.");
            }
        }
        Ok(log)
    })
}

/// A picture for a person: the first letter of their name, in a color of their own.
async fn avatar(
    State(simulator): State<Simulator>,
    Path(picture): Path<String>,
) -> Answer<Response> {
    simulator.with(|state| {
        let user = picture.strip_suffix(".png").and_then(|login| state.users.get(login));
        let user = user.ok_or_else(|| Failure::unsupported(&format!("/{picture}")))?;
        let letter = user.login.chars().next().unwrap_or('?').to_ascii_uppercase();
        let hue = user.login.bytes().map(u32::from).sum::<u32>() * 47 % 360;
        let picture = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">
            <rect width="40" height="40" fill="hsl({hue} 45% 45%)"/>
            <text x="20" y="28" font-family="sans-serif" font-size="22" text-anchor="middle"
            fill="white">{}</text></svg>"#,
            escape(&letter.to_string())
        );
        Ok(([(CONTENT_TYPE, "image/svg+xml")], picture).into_response())
    })
}

async fn oidc_keys(State(simulator): State<Simulator>) -> Json<Value> {
    Json(simulator.with(|state| json!({ "keys": [state.oidc_key.jwk("simulated")] })))
}

async fn oidc_configuration(State(simulator): State<Simulator>) -> Json<Value> {
    let issuer = simulator.urls().oidc;
    Json(json!({
        "jwks_uri": format!("{issuer}/.well-known/jwks"),
        "issuer": issuer,
        "id_token_signing_alg_values_supported": ["RS256"],
    }))
}
