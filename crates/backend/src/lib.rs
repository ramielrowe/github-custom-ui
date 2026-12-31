//! The backend. It signs people in, keeps their GitHub tokens, and serves the API that plugins use.

mod access;
mod answers;
pub mod api;
mod approvals;
mod archive;
mod audit;
mod auth;
pub mod config;
pub mod database;
pub mod error;
mod extract;
mod flights;
pub mod frontend;
pub mod github;
pub mod github_app;
mod health;
mod limits;
pub mod live;
mod live_data;
mod oidc;
mod remote_file;
pub mod sessions;
mod vault;
pub mod webhooks;
mod workflow_file;

use answers::Answers;
use approvals::policy::WorkflowFiles;
use auth::SignInLimit;
use axum::{
    Router,
    extract::Request,
    routing::{get, post},
};
use config::Settings;
use database::Database;
use github::GitHub;
use limits::Limits;
use live::Live;
use live_data::LiveData;
use oidc::SigningKeys;
use sessions::{AccessChecks, Refreshes};
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use vault::Vault;

pub const API_BASE_PATH: &str = "/api/v1";

#[derive(Clone)]
pub struct AppState {
    pub database: Database,
    pub settings: Arc<Settings>,
    pub github: GitHub,
    vault: Vault,
    pub refreshes: Refreshes,
    pub live: Live,
    access_checks: AccessChecks,
    sign_ins: SignInLimit,
    answers: Answers,
    limits: Limits,
    workflow_files: WorkflowFiles,
    signing_keys: SigningKeys,
    live_data: LiveData,
}

impl AppState {
    pub fn new(database: impl Into<Database>, settings: Settings) -> Self {
        let database = database.into();
        Self {
            live_data: LiveData::new(&database, settings.redis.as_ref()),
            database,
            github: GitHub::new(settings.github.clone()),
            vault: Vault::new(&settings.encryption_key),
            settings: Arc::new(settings),
            refreshes: Refreshes::default(),
            live: Live::default(),
            access_checks: AccessChecks::default(),
            sign_ins: SignInLimit::default(),
            answers: Answers::default(),
            limits: Limits::default(),
            workflow_files: WorkflowFiles::default(),
            signing_keys: SigningKeys::default(),
        }
    }

    /// The operator finds this in the log. It proves that they are the operator.
    pub fn setup_link(&self) -> String {
        let code = auth::setup_code(&self.settings);
        format!("{}auth/setup?setupCode={code}", self.settings.public_url)
    }
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .route("/webhooks/github", post(webhooks::receive))
        .route("/deploy-check", post(approvals::check::check))
        .route("/live-data/pass", post(live_data::give_pass))
        .route("/live-data", post(live_data::publish))
        .nest(API_BASE_PATH, api::router())
        .nest("/auth", auth::router(&state))
        .fallback(frontend::serve)
        // Without the query, because it can hold a sign-in code.
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request| {
            tracing::debug_span!("request", method = %request.method(), path = request.uri().path())
        }))
        .with_state(state)
}
