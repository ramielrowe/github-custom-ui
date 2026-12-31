use crate::AppState;
use axum::{extract::State, http::StatusCode};
use tracing::error;

/// Tells the host whether this copy can serve requests. It needs no sign-in, so it gives no details.
pub async fn health(State(state): State<AppState>) -> (StatusCode, &'static str) {
    match state.database.check().await {
        Ok(()) => (StatusCode::OK, "ok"),
        Err(cause) => {
            error!(%cause, "the database cannot be reached");
            (StatusCode::SERVICE_UNAVAILABLE, "the database cannot be reached")
        }
    }
}
