//! A backend and people who use it like a page does.

// Each file with tests uses other parts of this.
#![allow(dead_code, unused_imports, unused_macros)]

pub mod database;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use backend::{
    AppState,
    api::session::ActionName,
    app,
    config::Settings,
    database::Database,
    github::GitHubUrls,
    github_app::{GitHubApp, Registration},
    sessions::{self, Account},
};
use github_simulator::{AppInput, Simulator};
use serde_json::{Value, json};
use tower::ServiceExt;
use url::Url;

pub struct Backend {
    pub github: Simulator,
    pub state: AppState,
    pub app_id: u64,
}

pub fn settings(github: GitHubUrls, disabled_actions: Vec<ActionName>) -> Settings {
    Settings {
        public_url: "https://ci.example.com".parse().unwrap(),
        webhook_url: None,
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github,
        redis: None,
        frontend: None,
        disabled_actions,
    }
}

/// A backend for a simulated GitHub, with a registered app that can reach every repo.
pub async fn start(
    database: &Database,
    github: Simulator,
    disabled_actions: Vec<ActionName>,
) -> Backend {
    let url = Url::parse(&github.urls().web).unwrap();
    let settings = settings(GitHubUrls::simulated(&url, &url), disabled_actions);
    let state = AppState::new(database.clone(), settings);
    let app = github.add_app(AppInput::for_tests("https://ci.example.com/", "http://127.0.0.1:1/"));
    github.install(app.id, "alice", None);
    let registration = json!({
        "id": app.id, "slug": app.slug, "client_id": app.client_id,
        "client_secret": app.client_secret, "pem": app.private_key_pem(),
        "webhook_secret": null, "owner": { "id": 1, "login": "acme" },
    });
    let registration: Registration = serde_json::from_value(registration).unwrap();
    assert!(GitHubApp::save(&state, &registration).await.unwrap());
    Backend { github, state, app_id: app.id }
}

impl Backend {
    pub async fn sign_in(&self, login: &str) -> Person {
        let tokens = self.github.sign_in(self.app_id, login);
        let tokens = json!({ "access_token": tokens.access_token, "expires_in": 28800,
            "refresh_token": tokens.refresh_token });
        let user = reqwest::Client::builder().user_agent("tests").no_proxy().build().unwrap();
        let user = user.get(format!("{}/user", self.github.urls().api));
        let user = user.bearer_auth(tokens["access_token"].as_str().unwrap());
        let account: Account = user.send().await.unwrap().json().await.unwrap();
        let id = account.id;
        let app = GitHubApp::load(&self.state).await.unwrap().unwrap();
        let tokens = serde_json::from_value(tokens).unwrap();
        let cookie = sessions::create(&self.state, &app, account, tokens).await.unwrap();
        Person { app: app_of(&self.state), cookie, id }
    }
}

/// Whether the text has a person's token of the simulated GitHub in it, or the first part of one. The digits
/// count too, because a random cookie can contain `ghu_`.
pub fn has_token(text: &str) -> bool {
    ["ghu_", "ghr_"].iter().any(|kind| {
        let mut parts = text.split(kind).skip(1);
        parts.any(|rest| rest.bytes().take_while(u8::is_ascii_hexdigit).count() >= 16)
    })
}

pub fn app_of(state: &AppState) -> Router {
    app(state.clone())
}

pub struct Person {
    pub app: Router,
    pub cookie: String,
    pub id: u64,
}

impl Person {
    pub async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("cookie", format!("__Host-custom-ui-session={}", self.cookie))
            .header("x-custom-ui", "1")
            .header("x-custom-ui-person", self.id)
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())));
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(!has_token(&String::from_utf8_lossy(&body)), "a browser got a token");
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    pub async fn get(&self, path: &str) -> Value {
        let (status, body) = self.send("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.send("POST", path, Some(body)).await;
        assert!(status.is_success(), "{path}: {status} {answer}");
        answer
    }

    /// The code of the error.
    pub async fn refused(&self, method: &str, path: &str, body: Option<Value>) -> String {
        let (status, body) = self.send(method, path, body).await;
        assert!(!status.is_success(), "{path}: {body}");
        body["error"]["code"].as_str().unwrap_or_else(|| panic!("{path}: {status}")).to_owned()
    }

    /// Follows the cursor to the end, and gives one field of every item.
    pub async fn all(&self, path: &str, field: &str) -> Vec<Value> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let separator = if path.contains('?') { '&' } else { '?' };
            let page = self.get(&format!("{path}{separator}cursor={cursor}")).await;
            found.extend(page["items"].as_array().unwrap().iter().map(|item| item[field].clone()));
            match page["nextCursor"].as_str() {
                Some(next) => cursor = next.to_owned(),
                None => return found,
            }
        }
    }
}
