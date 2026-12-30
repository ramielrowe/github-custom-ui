//! The backend. It signs people in, keeps their GitHub tokens, and serves the API that plugins use.

pub mod api;
mod auth;
pub mod config;
pub mod error;
mod extract;
pub mod github;
pub mod github_app;
mod health;
pub mod sessions;
mod vault;

use axum::{Router, extract::Request, routing::get};
use config::Settings;
use github::GitHub;
use sqlx::{PgPool, migrate::Migrator};
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use vault::Vault;

/// Brings the database up to date. Several copies of the backend can run it at once.
pub static MIGRATIONS: Migrator = sqlx::migrate!();

pub const API_BASE_PATH: &str = "/api/v1";

#[derive(Clone)]
pub struct AppState {
    pub database: PgPool,
    pub settings: Arc<Settings>,
    pub github: GitHub,
    vault: Vault,
}

impl AppState {
    pub fn new(database: PgPool, settings: Settings) -> Self {
        Self {
            database,
            github: GitHub::new(settings.github.clone()),
            vault: Vault::new(&settings.encryption_key),
            settings: Arc::new(settings),
        }
    }
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .nest(API_BASE_PATH, api::router())
        .nest("/auth", auth::router(&state))
        .fallback(api::no_route)
        // Without the query, because it can hold a sign-in code.
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request| {
            tracing::debug_span!("request", method = %request.method(), path = request.uri().path())
        }))
        .with_state(state)
}
