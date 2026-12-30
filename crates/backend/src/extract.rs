//! Request parts that answer in the API's own error format when the input is wrong.

use crate::error::ApiError;
use axum::{
    extract::{FromRequest, FromRequestParts},
    http::{Uri, request::Parts},
};
use serde::de::DeserializeOwned;

/// The body has to be sent as `application/json`. Other sites can make a browser send a form with
/// the person's cookie, but not JSON.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct Json<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub struct Path<T>(pub T);

/// Unlike axum's own version, this one accepts a repeated key as a list. A key without a value
/// counts as not given.
pub struct Query<T>(pub T);

impl<T: DeserializeOwned, S: Sync> FromRequestParts<S> for Query<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let given = |pair: &&str| pair.split_once('=').is_some_and(|(_, value)| !value.is_empty());
        let query = parts.uri.query().unwrap_or_default();
        let query = query.split('&').filter(given).collect::<Vec<_>>().join("&");
        let uri = Uri::builder().path_and_query(format!("/?{query}")).build();
        let uri = uri.expect("a part of a valid query is valid");
        Ok(Self(axum_extra::extract::Query::try_from_uri(&uri)?.0))
    }
}
