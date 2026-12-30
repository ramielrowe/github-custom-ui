use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use backend::{AppState, app, config::Settings, github::GitHubUrls};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;
use tower::ServiceExt;

fn state(database: PgPool) -> AppState {
    let settings = Settings {
        public_url: "https://ci.example.com".parse().unwrap(),
        webhook_url: None,
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github: GitHubUrls::default(),
        frontend: None,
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

#[tokio::test]
async fn planned_routes_say_that_they_are_not_implemented() {
    let sha = "a".repeat(40);
    let json = |value: Value| Some(("application/json", value.to_string()));
    for (method, path, body) in [
        ("GET", "/repos?search=web", None),
        ("GET", "/repos/acme/web/runs?status=timed_out&workflowId=3", None),
        ("GET", "/approvals?state=requested&state=approved&repo=acme/web&canApprove=true", None),
        (
            "POST",
            "/repos/acme/web/workflows/3/dispatch",
            json(json!({ "ref": "main", "inputs": { "dry": true } })),
        ),
        ("POST", "/repos/acme/web/runs/3/rerun", json(json!({ "jobs": "failed" }))),
        ("POST", "/approvals/x/approve", json(json!({ "sha": sha }))),
    ] {
        let response = send(without_database(), method, &format!("/api/v1{path}"), body).await;
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED, "{method} {path}");
    }
}

#[tokio::test]
async fn bad_input_is_refused_in_the_api_error_format() {
    let dispatch = "/repos/acme/web/workflows/3/dispatch";
    for (method, path, body) in [
        ("GET", "/repos/acme/web/runs?brnach=main", None),
        ("GET", "/repos/acme/web/runs?status=nope", None),
        ("GET", "/repos/acme/web/runs/abc", None),
        ("GET", "/approvals?repo=../../x", None),
        ("GET", "/repos/acme/a%2Fb", None),
        ("GET", "/repos/../web", None),
        ("POST", dispatch, None),
        ("POST", dispatch, Some(("text/plain", r#"{"ref":"main"}"#.to_owned()))),
        ("POST", dispatch, Some(("application/json", "{".to_owned()))),
        (
            "POST",
            dispatch,
            Some(("application/json", json!({ "ref": "x".repeat(300_000) }).to_string())),
        ),
        (
            "POST",
            "/approvals/x/approve",
            Some(("application/json", json!({ "sha": "main" }).to_string())),
        ),
    ] {
        let response = send(without_database(), method, &format!("/api/v1{path}"), body).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{method} {path}");
        assert_eq!(json_of(response).await["error"]["code"], "invalid_request", "{method} {path}");
    }
}

#[tokio::test]
async fn an_empty_query_parameter_counts_as_not_given() {
    for (path, status) in [
        ("/approvals?repo=&state=&canApprove=&environment&cursor=", StatusCode::NOT_IMPLEMENTED),
        ("/approvals?repo=acme/web&repo=&repo=acme%2Fapi", StatusCode::NOT_IMPLEMENTED),
        ("/repos/acme/web/runs?branch=&status=&workflowId=", StatusCode::NOT_IMPLEMENTED),
        ("/github?path=", StatusCode::BAD_REQUEST),
    ] {
        let response = send(without_database(), "GET", &format!("/api/v1{path}"), None).await;
        assert_eq!(response.status(), status, "{path}");
    }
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

/// Uses the development stack's database. `.cargo/config.toml` says where it is.
#[sqlx::test]
async fn health_is_fine_with_a_database(database: PgPool) {
    let response = send(app(state(database)), "GET", "/health", None).await;
    assert_eq!(response.status(), StatusCode::OK);
}
