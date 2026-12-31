use axum::{
    Json,
    extract::rejection::{JsonRejection, PathRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use axum_extra::extract::QueryRejection;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::fmt::Display;
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    NotSignedIn,
    /// Someone else has signed in since the page was loaded. Another window can do that.
    PersonChanged,
    /// GitHub refused, because this person or the app lacks access.
    Forbidden,
    /// The operator switched this action off.
    ActionDisabled,
    /// It does not exist, or this person cannot see it. GitHub does not say which.
    NotFound,
    /// The thing changed since the page was loaded, or it is in the wrong state.
    Conflict,
    RateLimited,
    /// It is larger than what this API gives out.
    TooLarge,
    Internal,
    /// This version of the backend does not support it.
    NotImplemented,
    /// GitHub could not be reached, or answered with an error of its own.
    GithubUnavailable,
}

impl ErrorCode {
    pub fn status(self) -> StatusCode {
        match self {
            Self::InvalidRequest => StatusCode::BAD_REQUEST,
            Self::NotSignedIn => StatusCode::UNAUTHORIZED,
            Self::Forbidden | Self::ActionDisabled => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict | Self::PersonChanged => StatusCode::CONFLICT,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            Self::NotImplemented => StatusCode::NOT_IMPLEMENTED,
            Self::GithubUnavailable => StatusCode::BAD_GATEWAY,
        }
    }
}

/// How every API error is sent.
#[derive(Serialize, ToSchema)]
pub struct ErrorResponse {
    pub error: ErrorDetail,
}

#[derive(Clone, Debug, thiserror::Error, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct ErrorDetail {
    pub code: ErrorCode,
    /// Safe to show to the person.
    pub message: String,
    /// When to try again, if the code is `rate_limited`.
    pub retry_at: Option<DateTime<Utc>>,
}

/// What handlers return when they fail. The message goes to the browser.
pub type ApiError = ErrorDetail;
pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), retry_at: None }
    }

    /// Keeps the cause in the log, because it can hold things that people should not see.
    pub fn internal(cause: impl Display) -> Self {
        tracing::error!(%cause, "request failed");
        Self::new(ErrorCode::Internal, "Something went wrong")
    }

    pub fn not_signed_in() -> Self {
        Self::new(ErrorCode::NotSignedIn, "You are not signed in")
    }

    pub fn not_implemented() -> Self {
        Self::new(ErrorCode::NotImplemented, "The backend does not support this yet")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.code.status(), Json(ErrorResponse { error: self })).into_response()
    }
}

impl From<crate::database::Error> for ApiError {
    fn from(error: crate::database::Error) -> Self {
        Self::internal(error)
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(ErrorCode::InvalidRequest, rejection.body_text())
    }
}

impl From<PathRejection> for ApiError {
    fn from(rejection: PathRejection) -> Self {
        Self::new(ErrorCode::InvalidRequest, rejection.body_text())
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        Self::new(ErrorCode::InvalidRequest, rejection.body_text())
    }
}
