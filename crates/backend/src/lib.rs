//! The backend. It signs people in, keeps their GitHub tokens, and serves the API that plugins use.

pub mod api;
pub mod config;
pub mod error;
mod extract;
mod health;

use axum::{Router, routing::get};
use sqlx::PgPool;
use tower_http::trace::TraceLayer;

pub const API_BASE_PATH: &str = "/api/v1";

#[derive(Clone)]
pub struct AppState {
    pub database: PgPool,
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .nest(API_BASE_PATH, api::router())
        .fallback(api::no_route)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
