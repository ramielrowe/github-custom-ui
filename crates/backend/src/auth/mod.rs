//! The pages that people pass through to register the GitHub App and to sign in. They are plain
//! HTML from the backend, so they work before anything else does.

pub mod cookies;
pub mod pages;
mod setup;
mod sign_in;
mod trips;

pub use setup::setup_code;
pub use sign_in::{SignInLimit, signed_out_page};

use crate::AppState;
use axum::{
    Router,
    http::{
        HeaderValue,
        header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS},
    },
    routing::get,
};
use tower_http::set_header::SetResponseHeaderLayer;

pub fn router(state: &AppState) -> Router<AppState> {
    let policy = format!(
        "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' {}; \
         frame-ancestors 'none'; base-uri 'none'",
        state.github.urls.web
    );
    let policy = HeaderValue::from_str(&policy).expect("addresses are plain text");
    Router::new()
        .route("/sign-in", get(sign_in::start))
        .route("/signed-out", get(sign_in::signed_out))
        .route("/callback", get(sign_in::callback))
        .route("/setup", get(setup::page))
        .route("/setup/created", get(setup::created))
        .layer(SetResponseHeaderLayer::overriding(CONTENT_SECURITY_POLICY, policy))
        .layer(SetResponseHeaderLayer::overriding(
            CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        // The addresses hold codes.
        .layer(SetResponseHeaderLayer::overriding(
            REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
}
