use crate::{AppState, error::ApiError, github_app::AppError};
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use maud::{DOCTYPE, html};

/// Has no characters that HTML escapes.
const STYLE: &str = "
:root { color-scheme: light dark }
body { font: 16px/1.5 system-ui, sans-serif; max-width: 40rem; margin: 3rem auto; padding: 0 1rem }
button, .button { font: inherit; display: inline-block; padding: .5rem 1rem; border: 0;
  border-radius: 6px; background: #1f6feb; color: #fff; text-decoration: none; cursor: pointer }
";

pub fn layout(title: &str, content: maud::Html) -> Html<String> {
    let page = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                title { (title) " · GitHub Custom UI" }
                style { (STYLE) }
            }
            body {
                h1 { (title) }
                (content)
            }
        }
    };
    Html(page.into_string())
}

/// A page that says what went wrong, and what the person can do about it.
#[derive(Debug)]
pub struct Problem {
    status: StatusCode,
    title: &'static str,
    content: maud::Html,
}

impl Problem {
    pub fn new(status: StatusCode, title: &'static str, content: maud::Html) -> Self {
        Self { status, title, content }
    }

    /// The browser did not leave from here, or it left too long ago.
    pub fn lost(try_again: &str) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "Please try again",
            html! {
                p { "This browser did not start here, or it took too long." }
                p { a.button href=(try_again) { "Try again" } }
            },
        )
    }
}

impl From<ApiError> for Problem {
    fn from(error: ApiError) -> Self {
        let status = error.code.status();
        let content = html! { p { (error.message) ". Go back and try again." } };
        Self::new(status, "That did not work", content)
    }
}

impl From<crate::database::Error> for Problem {
    fn from(error: crate::database::Error) -> Self {
        ApiError::from(error).into()
    }
}

impl From<AppError> for Problem {
    fn from(error: AppError) -> Self {
        ApiError::from(error).into()
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (self.status, layout(self.title, self.content)).into_response()
    }
}

/// Where an owner of the organization finds a page about its apps on GitHub.
pub fn organization_settings(state: &AppState, page: &str) -> String {
    format!(
        "{}/organizations/{}/settings/{page}",
        state.github.urls.web, &*state.settings.organization
    )
}
