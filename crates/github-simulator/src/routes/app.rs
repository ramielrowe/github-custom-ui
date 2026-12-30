//! What an app calls as itself, with a token that it signs with its own key.

use super::{Answer, Failure, access::bearer, api_path, only};
use crate::{
    Simulator,
    state::{Delivery, State as GitHub},
};
use axum::{
    Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode, header::LINK, request::Parts},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<Simulator> {
    Router::new()
        .route("/app", get(get_app))
        .route("/app/installations", get(installations))
        .route("/app/hook/config", get(get_hook).patch(change_hook))
        .route("/app/hook/deliveries", get(list_deliveries))
        .route("/app/hook/deliveries/{id}", get(get_delivery))
        .route("/app/hook/deliveries/{id}/attempts", post(redeliver))
        .route("/app-manifests/{code}/conversions", post(convert_manifest))
        .route("/applications/{client_id}/token", delete(delete_token))
        .route("/applications/{client_id}/grant", delete(delete_grant))
}

/// The ID of the app that signed the request.
struct AppCaller(u64);

impl FromRequestParts<Simulator> for AppCaller {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, simulator: &Simulator) -> Answer<Self> {
        let refused = |message: &str| Failure::new(StatusCode::UNAUTHORIZED, message);
        let token = bearer(&parts.headers)
            .ok_or_else(|| refused("A JSON web token could not be decoded"))?;
        simulator.with(|state| {
            // The issuer can be the app ID, as a number or as text, or the client ID.
            let (app, claims) = state
                .apps
                .values()
                .find_map(|app| {
                    let claims = app.key.verify(token)?;
                    let issuer = &claims["iss"];
                    let own = *issuer == app.id
                        || issuer.as_str().is_some_and(|text| text.parse() == Ok(app.id))
                        || *issuer == app.client_id;
                    own.then_some((app.id, claims))
                })
                .ok_or_else(|| refused("A JSON web token could not be decoded"))?;
            let now = state.now().timestamp();
            let expires = claims["exp"].as_i64().unwrap_or(0);
            if expires <= now {
                return Err(refused("'Expiration time' claim ('exp') must be a numeric value representing the future time at which the assertion expires"));
            }
            if expires > now + 600 {
                return Err(refused("'Expiration time' claim ('exp') is too far in the future"));
            }
            if claims["iat"].as_i64().is_none_or(|issued| issued > now) {
                return Err(refused("'Issued at' claim ('iat') must be an Integer representing the time that the assertion was issued"));
            }
            Ok(Self(app))
        })
    }
}

async fn get_app(State(simulator): State<Simulator>, AppCaller(app): AppCaller) -> Json<Value> {
    Json(simulator.with(|state| state.app_json(&state.apps[&app])))
}

async fn installations(
    State(simulator): State<Simulator>,
    AppCaller(app): AppCaller,
) -> Json<Value> {
    Json(simulator.with(|state| {
        let app = &state.apps[&app];
        json!(app.installation.iter().map(|_| state.installation_json(app)).collect::<Vec<_>>())
    }))
}

fn hook_json(state: &GitHub, app: u64) -> Json<Value> {
    let hook = &state.apps[&app].webhook;
    Json(json!({
        "url": hook.url,
        "content_type": "json",
        "insecure_ssl": "0",
        "secret": (!hook.secret.is_empty()).then_some("********"),
    }))
}

async fn get_hook(State(simulator): State<Simulator>, AppCaller(app): AppCaller) -> Json<Value> {
    simulator.with(|state| hook_json(state, app))
}

#[derive(Deserialize)]
struct HookChange {
    url: Option<String>,
    secret: Option<String>,
}

async fn change_hook(
    State(simulator): State<Simulator>,
    AppCaller(app): AppCaller,
    Json(change): Json<HookChange>,
) -> Json<Value> {
    simulator.with(|state| {
        let hook = &mut state.apps.get_mut(&app).expect("the app exists").webhook;
        if let Some(url) = change.url {
            // GitHub has no way to switch on a webhook here.
            hook.url = url;
        }
        hook.secret = change.secret.unwrap_or_else(|| hook.secret.clone());
        hook_json(state, app)
    })
}

#[derive(Deserialize)]
struct DeliveryQuery {
    per_page: Option<usize>,
    /// The ID of the first delivery to give.
    cursor: Option<u64>,
    status: Option<String>,
}

async fn list_deliveries(
    State(simulator): State<Simulator>,
    AppCaller(app): AppCaller,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<DeliveryQuery>,
) -> Answer<Response> {
    only(&uri, &["cursor", "status"])?;
    let statuses = match query.status.as_deref() {
        None => 0..=599,
        Some("success") => 200..=399,
        Some("failure") => 400..=599,
        Some(_) => return Err(Failure::unprocessable("The status is not supported")),
    };
    simulator.with(|state| {
        let size = query.per_page.unwrap_or(30).clamp(1, 100);
        let start = query.cursor.unwrap_or(u64::MAX);
        let mut found: Vec<&Delivery> = state
            .deliveries
            .iter()
            .rev()
            .filter(|delivery| {
                delivery.app == app
                    && delivery.id <= start
                    && state.is_listed(delivery)
                    && statuses.contains(&delivery.status_code)
            })
            .take(size + 1)
            .collect();
        let mut headers = HeaderMap::new();
        if found.len() > size {
            let next = found.pop().expect("there is one more").id;
            let url = format!("{}{}", state.urls.api, api_path(&uri));
            let status = query.status.map(|status| format!("&status={status}"));
            let status = status.unwrap_or_default();
            let link = format!("<{url}?per_page={size}&cursor={next}{status}>; rel=\"next\"");
            headers.insert(LINK, link.parse().expect("links are plain text"));
        }
        let items: Vec<_> =
            found.into_iter().map(|delivery| state.delivery_json(delivery)).collect();
        Ok((headers, Json(items)).into_response())
    })
}

impl GitHub {
    /// Leaves out what has no answer yet, and what GitHub forgets after three days.
    fn is_listed(&self, delivery: &Delivery) -> bool {
        delivery.status_code != 0 && delivery.delivered_at > self.now() - chrono::TimeDelta::days(3)
    }
}

async fn get_delivery(
    State(simulator): State<Simulator>,
    AppCaller(app): AppCaller,
    Path(id): Path<u64>,
) -> Answer {
    simulator.with(|state| {
        let delivery =
            state.delivery(id).filter(|delivery| delivery.app == app && state.is_listed(delivery));
        let delivery = delivery.ok_or_else(Failure::not_found)?;
        let mut value = state.delivery_json(delivery);
        value["request"] = json!({
            "headers": { "X-GitHub-Event": delivery.event, "X-GitHub-Delivery": delivery.guid },
            "payload": serde_json::from_str::<Value>(&delivery.payload).expect("payloads are JSON"),
        });
        Ok(Json(value))
    })
}

async fn redeliver(
    State(simulator): State<Simulator>,
    AppCaller(app): AppCaller,
    Path(id): Path<u64>,
) -> Answer<(StatusCode, Json<Value>)> {
    simulator.with(|state| {
        let kept = state.delivery(id).is_some_and(|delivery| state.is_listed(delivery));
        if kept && state.redeliver(app, id) {
            Ok((StatusCode::ACCEPTED, Json(json!({}))))
        } else {
            Err(Failure::not_found())
        }
    })
}

/// Gives a new app's credentials, once.
async fn convert_manifest(
    State(simulator): State<Simulator>,
    Path(code): Path<String>,
) -> Answer<(StatusCode, Json<Value>)> {
    simulator.with(|state| {
        let code = state.manifest_codes.remove(&code).ok_or_else(Failure::not_found)?;
        if code.expires_at <= state.now() {
            return Err(Failure::not_found());
        }
        let app = &state.apps[&code.app];
        let mut value = state.app_json(app);
        value["client_secret"] = json!(app.client_secret);
        value["webhook_secret"] =
            json!(Some(&app.webhook.secret).filter(|secret| !secret.is_empty()));
        value["pem"] = json!(app.private_key_pem());
        Ok((StatusCode::CREATED, Json(value)))
    })
}

#[derive(Deserialize)]
struct TokenInput {
    access_token: String,
}

/// Finds a sign-in from the app's client ID and secret, and one of its tokens.
fn find_grant(
    state: &GitHub,
    headers: &HeaderMap,
    client_id: &str,
    input: &TokenInput,
) -> Answer<(u64, String)> {
    let app = state.apps.values().find(|app| {
        let expected = STANDARD.encode(format!("{}:{}", app.client_id, app.client_secret));
        app.client_id == client_id
            && headers
                .get("authorization")
                .is_some_and(|value| *value == format!("Basic {expected}"))
    });
    let app = app.ok_or_else(Failure::not_found)?.id;
    let grant = state
        .grants
        .iter()
        .find(|grant| grant.app == app && grant.access_token == input.access_token);
    grant.map(|grant| (app, grant.login.clone())).ok_or_else(Failure::not_found)
}

/// Ends one sign-in.
async fn delete_token(
    State(simulator): State<Simulator>,
    Path(client_id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<TokenInput>,
) -> Answer<StatusCode> {
    simulator.with(|state| {
        find_grant(state, &headers, &client_id, &input)?;
        state.grants.retain(|grant| grant.access_token != input.access_token);
        Ok(StatusCode::NO_CONTENT)
    })
}

/// Ends all of a person's sign-ins to the app.
async fn delete_grant(
    State(simulator): State<Simulator>,
    Path(client_id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<TokenInput>,
) -> Answer<StatusCode> {
    let (app, login) = simulator.with(|state| find_grant(state, &headers, &client_id, &input))?;
    simulator.revoke_authorization(app, &login);
    Ok(StatusCode::NO_CONTENT)
}
