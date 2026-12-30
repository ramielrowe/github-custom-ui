mod access;
mod actions;
mod app;
mod deployments;
mod limits;
mod repos;
mod web;

use crate::Simulator;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, Uri, header::LINK},
    middleware,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router(simulator: Simulator) -> Router {
    let api = Router::new()
        .merge(repos::router())
        .merge(actions::router())
        .merge(deployments::router())
        // Only the routes above count towards a person's limit.
        .layer(middleware::from_fn_with_state(simulator.clone(), limits::apply))
        .merge(app::router())
        .fallback(unsupported);
    Router::new().nest("/api", api).merge(web::router()).fallback(unsupported).with_state(simulator)
}

async fn unsupported(method: axum::http::Method, uri: Uri) -> Failure {
    Failure::new(
        StatusCode::NOT_IMPLEMENTED,
        format!("The simulated GitHub does not support {method} {uri}"),
    )
}

/// An error in GitHub's form.
#[derive(Debug)]
pub struct Failure(StatusCode, String);

pub type Answer<T = Json<Value>> = Result<T, Failure>;

impl Failure {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self(status, message.into())
    }

    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "Not Found")
    }

    fn unprocessable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body =
            json!({ "message": self.1, "documentation_url": "https://docs.github.com/rest" });
        (self.0, Json(body)).into_response()
    }
}

/// The path as clients of the API know it.
fn api_path(uri: &Uri) -> &str {
    uri.path().strip_prefix("/api").unwrap_or(uri.path())
}

#[derive(Deserialize)]
struct PageQuery {
    page: Option<usize>,
    per_page: Option<usize>,
}

impl PageQuery {
    /// Cuts out one page, and links to the pages around it like GitHub does.
    fn cut<T>(&self, url: &str, uri: &Uri, items: Vec<T>) -> (HeaderMap, Vec<T>) {
        let size = self.per_page.unwrap_or(30).clamp(1, 100);
        let page = self.page.unwrap_or(1).max(1);
        let last = items.len().div_ceil(size).max(1);
        let link = |to: usize, name: &str| {
            let query = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .filter(|(key, _)| key != "page")
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .chain([("page".to_owned(), to.to_string())]);
            let query =
                url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish();
            format!("<{url}{}?{query}>; rel=\"{name}\"", api_path(uri))
        };
        let mut links = Vec::new();
        if page > 1 {
            links.extend([link(page - 1, "prev"), link(1, "first")]);
        }
        if page < last {
            links.extend([link(page + 1, "next"), link(last, "last")]);
        }
        let mut headers = HeaderMap::new();
        if !links.is_empty() {
            headers.insert(LINK, links.join(", ").parse().expect("links are plain text"));
        }
        (headers, items.into_iter().skip((page - 1) * size).take(size).collect())
    }
}

/// Answers with one page of a list that GitHub wraps in an object with a total.
fn counted(page: &PageQuery, url: &str, uri: &Uri, name: &str, items: Vec<Value>) -> Response {
    let total = items.len();
    let (headers, items) = page.cut(url, uri, items);
    let mut body = json!({ "total_count": total });
    body[name] = json!(items);
    (headers, Json(body)).into_response()
}
