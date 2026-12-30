//! The built frontend. Its files contain the operator's plugins, so only signed-in people get them.

use crate::{
    AppState, api,
    auth::{pages::Problem, signed_out_page},
    sessions::SignedIn,
};
use anyhow::{Context, ensure};
use axum::{
    extract::{Request, State},
    http::{
        HeaderName, HeaderValue, Method,
        header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, X_CONTENT_TYPE_OPTIONS},
    },
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use std::path::{Path, PathBuf};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

/// The backend's own addresses. Under these, a wrong address is an error and not a page.
const BACKEND: [&str; 4] = ["api", "auth", "health", "webhooks"];

const HEADERS: [(HeaderName, &str); 4] = [
    // Neither a proxy nor the browser may keep a copy that outlives the session.
    (CACHE_CONTROL, "no-store"),
    // The page has the rest of its policy inside, where this part has no effect.
    (CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"),
    (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    // The session's cookie also comes along when a page on a sibling domain loads a script from here.
    (HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
];

/// A folder that `npm run build` made.
#[derive(Clone)]
pub struct Frontend {
    folder: PathBuf,
}

impl Frontend {
    pub fn open(folder: &Path) -> anyhow::Result<Self> {
        ensure!(folder.join("index.html").is_file(), "FRONTEND_DIR has no index.html");
        // Relative paths would follow a later change of the working directory.
        let folder = folder.canonicalize().context("FRONTEND_DIR cannot be read")?;
        Ok(Self { folder })
    }

    async fn answer(&self, request: Request) -> Response {
        let files = ServeDir::new(&self.folder);
        // A missing file has to fail as one, and not as a page that is no script.
        if request.uri().path().starts_with("/assets/") {
            return files.oneshot(request).await.into_response();
        }
        // The router in the browser knows the pages.
        let page = ServeFile::new(self.folder.join("index.html"));
        files.fallback(page).oneshot(request).await.into_response()
    }
}

/// Answers every address that is not the backend's own. Without a session, the answer is the same
/// whether there is such a file or page or not, so it tells nothing about the plugins.
pub async fn serve(State(state): State<AppState>, jar: CookieJar, request: Request) -> Response {
    let first = request.uri().path().split('/').nth(1).unwrap_or_default();
    let readable = matches!(*request.method(), Method::GET | Method::HEAD);
    let Some(frontend) = &state.settings.frontend else {
        return api::no_route().await.into_response();
    };
    if !readable || BACKEND.contains(&first) {
        return api::no_route().await.into_response();
    }

    let mut response = match SignedIn::find(&state, &jar).await {
        Ok(Some(_)) => frontend.answer(request).await,
        Ok(None) => Redirect::to(&signed_out_page(request.uri())).into_response(),
        Err(error) => Problem::from(error).into_response(),
    };
    for (name, value) in HEADERS {
        response.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    response
}
