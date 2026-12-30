//! Request parts that answer in the API's own error format when the input is wrong.

use crate::error::ApiError;
use axum::extract::{FromRequest, FromRequestParts};

/// The body has to be sent as `application/json`. Other sites can make a browser send a form with
/// the person's cookie, but not JSON.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct Json<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub struct Path<T>(pub T);

/// Unlike axum's own version, this one accepts a repeated key as a list.
#[derive(FromRequestParts)]
#[from_request(via(axum_extra::extract::Query), rejection(ApiError))]
pub struct Query<T>(pub T);
