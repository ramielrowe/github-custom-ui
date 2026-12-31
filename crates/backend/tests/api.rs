mod support;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use backend::{AppState, app, config::Settings, database::Database, github::GitHubUrls};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use support::database::on_both;
use tower::ServiceExt;

fn state(database: impl Into<Database>) -> AppState {
    let settings = Settings {
        public_url: "https://ci.example.com".parse().unwrap(),
        webhook_url: None,
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github: GitHubUrls::default(),
        redis: None,
        frontend: None,
        disabled_actions: Vec::new(),
    };
    AppState::new(database, settings)
}

/// A backend whose database does not exist, for tests that never reach it.
fn without_database() -> Router {
    let database = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy("postgres://127.0.0.1:1/none")
        .unwrap();
    app(state(database))
}

async fn send(app: Router, method: &str, path: &str, body: Option<(&str, String)>) -> Response {
    let mut request = Request::builder().method(method).uri(path).header("x-custom-ui", "1");
    if let Some((content_type, _)) = &body {
        request = request.header("content-type", *content_type);
    }
    let body = body.map_or_else(Body::empty, |(_, text)| Body::from(text));
    app.oneshot(request.body(body).unwrap()).await.unwrap()
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn nobody_is_signed_in_without_a_cookie() {
    let response = send(without_database(), "GET", "/api/v1/session", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(json_of(response).await, json!({ "status": "signed_out" }));
}

/// Without a cookie, the answer never depends on what was asked.
#[tokio::test]
async fn strangers_get_nothing() {
    let description: Value = serde_json::from_str(&backend::api::openapi_json()).unwrap();
    let mut checked = 0;
    for (path, operations) in description["paths"].as_object().unwrap() {
        // Everyone can ask who is signed in.
        if path == "/session" {
            continue;
        }
        for method in operations.as_object().unwrap().keys() {
            let path = path.replace(['{', '}'], "");
            let app = without_database();
            let response = send(app, &method.to_uppercase(), &format!("/api/v1{path}"), None).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_eq!(json_of(response).await["error"]["code"], "not_signed_in");
            checked += 1;
        }
    }
    assert!(checked > 20);
}

/// What a form on another site can make a browser send.
#[tokio::test]
async fn changes_from_other_sites_are_refused() {
    let description: Value = serde_json::from_str(&backend::api::openapi_json()).unwrap();
    let mut checked = 0;
    for (path, operations) in description["paths"].as_object().unwrap() {
        for method in operations.as_object().unwrap().keys().filter(|method| *method != "get") {
            let path = path.replace(['{', '}'], "");
            let request = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(format!("/api/v1{path}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::empty());
            let response = without_database().oneshot(request.unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{method} {path}");
            let message = json_of(response).await["error"]["message"].to_string();
            assert!(message.contains("x-custom-ui"), "{method} {path}: {message}");
            checked += 1;
        }
    }
    assert!(checked > 9);
}

#[tokio::test]
async fn unknown_routes_use_the_api_error_format() {
    for (method, path) in [("GET", "/nope"), ("GET", "/"), ("PUT", "/session")] {
        let response = send(without_database(), method, &format!("/api/v1{path}"), None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(json_of(response).await["error"]["code"], "not_found");
    }
}

#[tokio::test]
async fn health_reports_a_missing_database() {
    let response = send(without_database(), "GET", "/health", None).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

/// Uses the development stack's database for PostgreSQL. `.cargo/config.toml` says where it is.
async fn health_is_fine_with_a_database(database: Database) {
    let response = send(app(state(database)), "GET", "/health", None).await;
    assert_eq!(response.status(), StatusCode::OK);
}

on_both! {
    health_is_fine_with_a_database,
}
