use super::Failure;
use crate::{Simulator, state::RateWindow};
use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{
        HeaderMap, HeaderValue, Method, StatusCode,
        header::{ETAG, IF_NONE_MATCH},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::TimeDelta;
use sha2::{Digest, Sha256};

/// Counts requests against a person's limit, and answers 304 to one that already has the content.
/// GitHub does not count those.
pub async fn apply(State(simulator): State<Simulator>, request: Request, next: Next) -> Response {
    let caller = simulator.with(|state| state.caller(request.headers()));
    // The route itself refuses a bad token.
    let Some(caller) = caller else { return next.run(request).await };

    if !simulator.with(|state| state.count_request(&caller.login)) {
        let refused = Failure::new(StatusCode::FORBIDDEN, "API rate limit exceeded for user");
        return with_limits(&simulator, &caller.login, refused.into_response());
    }

    let known = request.headers().get(IF_NONE_MATCH).cloned();
    let is_get = request.method() == Method::GET;
    let mut response = next.run(request).await;
    if is_get && response.status() == StatusCode::OK {
        let (mut parts, body) = response.into_parts();
        let bytes = to_bytes(body, usize::MAX).await.expect("the simulator's own answer");
        let tag = HeaderValue::from_str(&format!("W/\"{}\"", hex::encode(Sha256::digest(&bytes))));
        let tag = tag.expect("plain text");
        parts.headers.insert(ETAG, tag.clone());
        response = if known.as_ref() == Some(&tag) {
            simulator.with(|state| state.uncount_request(&caller.login));
            (StatusCode::NOT_MODIFIED, HeaderMap::from_iter([(ETAG, tag)])).into_response()
        } else {
            Response::from_parts(parts, Body::from(bytes))
        };
    }
    with_limits(&simulator, &caller.login, response)
}

fn with_limits(simulator: &Simulator, login: &str, mut response: Response) -> Response {
    let (limit, used, resets_at) = simulator.with(|state| {
        let window = &state.rate_used[login];
        (state.rate_limit, window.used, window.resets_at.timestamp())
    });
    for (name, value) in [
        ("x-ratelimit-limit", limit),
        ("x-ratelimit-used", used),
        ("x-ratelimit-remaining", limit.saturating_sub(used)),
        ("x-ratelimit-reset", resets_at.unsigned_abs()),
    ] {
        response.headers_mut().insert(name, value.into());
    }
    response
}

impl crate::state::State {
    /// Gives false when the person has used up this hour.
    fn count_request(&mut self, login: &str) -> bool {
        let now = self.now();
        let limit = self.rate_limit;
        let fresh = || RateWindow { used: 0, resets_at: now + TimeDelta::hours(1) };
        let window = self.rate_used.entry(login.to_owned()).or_insert_with(fresh);
        if window.resets_at <= now {
            *window = fresh();
        }
        let allowed = window.used < limit;
        window.used += u64::from(allowed);
        allowed
    }

    fn uncount_request(&mut self, login: &str) {
        if let Some(window) = self.rate_used.get_mut(login) {
            window.used = window.used.saturating_sub(1);
        }
    }
}
