//! The client for GitHub's REST API and its sign-in.

use crate::error::{ApiError, ErrorCode};
use chrono::{DateTime, TimeDelta, Utc};
use jsonwebtoken::jwk::JwkSet;
use reqwest::{
    Client, Method, RequestBuilder, Response, StatusCode,
    header::{CONTENT_LENGTH, HeaderMap, IF_NONE_MATCH, LINK, RANGE},
    redirect::Policy,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use url::Url;

const API_VERSION: &str = "2026-03-10";

/// Logs can be large.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Where each part of GitHub is, without a slash at the end.
#[derive(Clone, Debug)]
pub struct GitHubUrls {
    /// The website, as browsers reach it.
    pub web: String,
    /// The website, as the backend reaches it. Only a simulated GitHub has another address here.
    pub web_internal: String,
    pub api: String,
    /// Who signs the tokens with which jobs prove which run they belong to.
    pub oidc: String,
}

impl Default for GitHubUrls {
    fn default() -> Self {
        Self {
            web: "https://github.com".into(),
            web_internal: "https://github.com".into(),
            api: "https://api.github.com".into(),
            oidc: "https://token.actions.githubusercontent.com".into(),
        }
    }
}

impl GitHubUrls {
    pub fn simulated(for_browsers: &Url, for_backend: &Url) -> Self {
        let internal = for_backend.as_str().trim_end_matches('/');
        Self {
            web: for_browsers.as_str().trim_end_matches('/').to_owned(),
            web_internal: internal.to_owned(),
            api: format!("{internal}/api"),
            oidc: format!("{internal}/oidc"),
        }
    }
}

/// Who a request is from.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    Nobody,
    /// A person's token, or one that the app signed for itself.
    Bearer(&'a str),
    /// The app's client ID and secret.
    Client(&'a str, &'a str),
}

/// None of these hold a token or a code, so they can be logged.
#[derive(Debug, thiserror::Error)]
pub enum GitHubError {
    #[error("GitHub cannot be reached: {0}")]
    Unavailable(String),
    #[error("GitHub did not accept the token")]
    Unauthorized,
    #[error("GitHub's rate limit is used up until {retry_at}")]
    RateLimited { retry_at: DateTime<Utc> },
    #[error("GitHub's answer was not understood: {0}")]
    Unexpected(String),
    #[error("GitHub answered {status}: {message}")]
    Refused { status: StatusCode, message: String },
}

impl From<reqwest::Error> for GitHubError {
    fn from(error: reqwest::Error) -> Self {
        let not_understood = error.is_decode();
        // Some addresses hold a code. The debug form also gives the cause, such as a timeout.
        let cause = format!("{:?}", error.without_url());
        if not_understood { Self::Unexpected(cause) } else { Self::Unavailable(cause) }
    }
}

impl From<GitHubError> for ApiError {
    fn from(error: GitHubError) -> Self {
        let code = match &error {
            GitHubError::Unauthorized => return Self::not_signed_in(),
            GitHubError::RateLimited { retry_at } => {
                let message = "GitHub's rate limit is used up. Try again later";
                let error = Self::new(ErrorCode::RateLimited, message);
                return Self { retry_at: Some(*retry_at), ..error };
            }
            GitHubError::Unavailable(cause) => {
                tracing::warn!(%cause, "GitHub is unavailable");
                return Self::new(ErrorCode::GithubUnavailable, "GitHub cannot be reached");
            }
            GitHubError::Unexpected(_) => return Self::internal(error),
            GitHubError::Refused { status, .. } => match *status {
                StatusCode::FORBIDDEN => ErrorCode::Forbidden,
                StatusCode::NOT_FOUND | StatusCode::GONE => ErrorCode::NotFound,
                StatusCode::CONFLICT => ErrorCode::Conflict,
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                    ErrorCode::InvalidRequest
                }
                _ => return Self::internal(error),
            },
        };
        Self::new(code, error.to_string())
    }
}

/// What a person's sign-in or a refresh gives. It has no `Debug`, to keep the tokens out of logs.
#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    /// In seconds. An app can be set to give tokens that do not expire, without these two.
    pub expires_in: Option<i64>,
    pub refresh_token: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// GitHub's own code for the problem, such as `bad_refresh_token`.
    #[error("GitHub refused to give a token: {0}")]
    Refused(String),
    #[error(transparent)]
    GitHub(#[from] GitHubError),
}

pub struct FileEnd {
    pub bytes: Vec<u8>,
    /// The start of the file is missing.
    pub truncated: bool,
}

#[derive(Clone)]
pub struct GitHub {
    http: Client,
    pub urls: Arc<GitHubUrls>,
}

impl GitHub {
    pub fn new(urls: GitHubUrls) -> Self {
        let http = Client::builder()
            .user_agent("github-custom-ui")
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            // A redirect could take a token to another address.
            .redirect(Policy::none())
            .build()
            .expect("the settings are valid");
        Self { http, urls: Arc::new(urls) }
    }

    /// Sends a request to a path of the API. A redirect counts as an answer.
    pub async fn send(
        &self,
        auth: Auth<'_>,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response, GitHubError> {
        self.send_unless(auth, method, path, body, None).await
    }

    /// Like `send`, but GitHub answers 304 without the data if it still has the given ETag. That does
    /// not count towards the person's rate limit.
    pub async fn send_unless(
        &self,
        auth: Auth<'_>,
        method: Method,
        path: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> Result<Response, GitHubError> {
        // Otherwise a path like `.example.com` would change the host.
        assert!(path.starts_with('/'), "a path starts with a slash");
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.urls.api))
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", API_VERSION);
        request = match auth {
            Auth::Nobody => request,
            Auth::Bearer(token) => request.bearer_auth(token),
            Auth::Client(id, secret) => request.basic_auth(id, Some(secret)),
        };
        request = match body {
            Some(body) => request.json(body),
            // Without this, a server may refuse a change that has no body.
            None if method != Method::GET => request.header(CONTENT_LENGTH, 0),
            None => request,
        };
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = request.send().await?;
        if response.status().is_success() || response.status().is_redirection() {
            return Ok(response);
        }
        Err(failure(response).await)
    }

    /// The path to try instead, when GitHub answers that something has moved within the API.
    pub fn moved_to(&self, response: &Response) -> Option<String> {
        if !matches!(response.status().as_u16(), 301 | 302 | 307 | 308) {
            return None;
        }
        let location = response.headers().get("location")?.to_str().ok()?;
        let path = location.strip_prefix(&self.urls.api)?;
        path.starts_with('/').then(|| path.to_owned())
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        auth: Auth<'_>,
        path: &str,
    ) -> Result<T, GitHubError> {
        Ok(self.send(auth, Method::GET, path, None).await?.json().await?)
    }

    /// A download from an address that GitHub gave for a file. The address works without a token, so it is
    /// a secret, and the request has none.
    pub fn download(&self, address: &str, timeout: Duration) -> RequestBuilder {
        self.http.get(address).timeout(timeout)
    }

    /// The keys with which GitHub signs the tokens of jobs.
    pub async fn signing_keys(&self) -> Result<JwkSet, GitHubError> {
        let url = format!("{}/.well-known/jwks", self.urls.oidc);
        let response = self.http.get(url).send().await?;
        if !response.status().is_success() {
            return Err(failure(response).await);
        }
        Ok(response.json().await?)
    }

    /// Downloads the last part of a file from an address that GitHub gave for it, with at most `most`
    /// bytes. The address works without a token, so it is a secret too. Gives nothing if there is no
    /// such file.
    pub async fn download_end(
        &self,
        address: &str,
        most: usize,
    ) -> Result<Option<FileEnd>, GitHubError> {
        let get = || self.download(address, DOWNLOAD_TIMEOUT);
        let mut response = get().send().await?;
        let status = response.status();
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Ok(None);
        }
        if status != StatusCode::OK {
            return Err(GitHubError::Unavailable(format!("a download answered {status}")));
        }
        let mut truncated = false;
        let size = response.content_length().unwrap_or_default();
        if let Some(start) = size.checked_sub(most as u64).filter(|start| *start > 0) {
            let end = get().header(RANGE, format!("bytes={start}-")).send().await?;
            // A server may ignore the range. Then the loop below leaves out the start.
            if end.status() == StatusCode::PARTIAL_CONTENT {
                (response, truncated) = (end, true);
            }
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > 2 * most {
                bytes.drain(..bytes.len() - most);
                truncated = true;
            }
        }
        if bytes.len() > most {
            bytes.drain(..bytes.len() - most);
            truncated = true;
        }
        Ok(Some(FileEnd { bytes, truncated }))
    }

    /// Swaps a sign-in code or a refresh token for new tokens.
    pub async fn exchange(&self, form: &[(&str, &str)]) -> Result<Tokens, TokenError> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Answer {
            Tokens(Tokens),
            Refused { error: String },
        }
        let url = format!("{}/login/oauth/access_token", self.urls.web_internal);
        let request = self.http.post(url).header("accept", "application/json").form(form);
        let response = request.send().await.map_err(GitHubError::from)?;
        if !response.status().is_success() {
            return Err(failure(response).await.into());
        }
        // GitHub answers 200 even when it refuses.
        match response.json().await.map_err(GitHubError::from)? {
            Answer::Tokens(tokens) => Ok(tokens),
            Answer::Refused { error } => Err(TokenError::Refused(error)),
        }
    }
}

/// The query of the next page of a list. Only the query, because GitHub can write the path differently
/// from the one that was asked for.
pub fn next_page(headers: &HeaderMap) -> Option<String> {
    let links = headers.get(LINK)?.to_str().ok()?;
    let next = links.split(',').find(|link| link.contains("rel=\"next\""))?;
    let address = next.split_once('<')?.1.split_once('>')?.0;
    Url::parse(address).ok()?.query().map(str::to_owned)
}

async fn failure(response: Response) -> GitHubError {
    #[derive(Deserialize)]
    struct Body {
        message: String,
    }
    let status = response.status();
    let limited_until = limited_until(status, response.headers());
    let message = match response.json::<Body>().await {
        Ok(body) => body.message,
        Err(_) => "no message".into(),
    };
    if status == StatusCode::UNAUTHORIZED {
        return GitHubError::Unauthorized;
    }
    if status.is_server_error() {
        return GitHubError::Unavailable(format!("it answered {status}: {message}"));
    }
    if let Some(retry_at) = limited_until {
        return GitHubError::RateLimited { retry_at };
    }
    // GitHub can leave out the headers for its second kind of limit, and asks to wait a minute.
    let mentions_limit = message.to_lowercase().contains("rate limit");
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN && mentions_limit
    {
        return GitHubError::RateLimited { retry_at: Utc::now() + TimeDelta::minutes(1) };
    }
    GitHubError::Refused { status, message }
}

fn limited_until(status: StatusCode, headers: &HeaderMap) -> Option<DateTime<Utc>> {
    if !matches!(status, StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) {
        return None;
    }
    let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<i64>().ok();
    if let Some(seconds) = number("retry-after") {
        return Utc::now().checked_add_signed(TimeDelta::try_seconds(seconds)?);
    }
    (number("x-ratelimit-remaining") == Some(0))
        .then(|| DateTime::from_timestamp(number("x-ratelimit-reset")?, 0))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::Response as Answer, routing::get};

    async fn error_for(status: u16, headers: &[(&str, &str)], body: &str) -> GitHubError {
        let mut answer = Answer::builder().status(status);
        for (name, value) in headers {
            answer = answer.header(*name, *value);
        }
        let answer = answer.body(body.to_owned()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let router = Router::new().route("/api/x", get(async move || answer));
        tokio::spawn(async move { axum::serve(listener, router).await });
        let github = GitHub::new(GitHubUrls::simulated(&url, &url));
        github.send(Auth::Nobody, Method::GET, "/x", None).await.unwrap_err()
    }

    #[tokio::test]
    async fn failures_become_api_errors() {
        for (status, headers, body, code) in [
            (401, vec![], r#"{"message":"Bad credentials"}"#, ErrorCode::NotSignedIn),
            (403, vec![], r#"{"message":"No access"}"#, ErrorCode::Forbidden),
            (403, vec![("x-ratelimit-remaining", "12")], "{}", ErrorCode::Forbidden),
            (
                403,
                vec![("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1900000000")],
                "{}",
                ErrorCode::RateLimited,
            ),
            (429, vec![("retry-after", "30")], "{}", ErrorCode::RateLimited),
            (
                403,
                vec![],
                r#"{"message":"You have exceeded a secondary rate limit"}"#,
                ErrorCode::RateLimited,
            ),
            (404, vec![], r#"{"message":"Not Found"}"#, ErrorCode::NotFound),
            (410, vec![], r#"{"message":"Gone"}"#, ErrorCode::NotFound),
            (409, vec![], r#"{"message":"Wrong state"}"#, ErrorCode::Conflict),
            (422, vec![], r#"{"message":"No"}"#, ErrorCode::InvalidRequest),
            (418, vec![], "teapot", ErrorCode::Internal),
            (502, vec![], "<html>", ErrorCode::GithubUnavailable),
        ] {
            let error = ApiError::from(error_for(status, &headers, body).await);
            assert_eq!(error.code, code, "{status} {body}");
            assert_eq!(error.retry_at.is_some(), code == ErrorCode::RateLimited);
        }
    }

    #[test]
    fn the_next_page_comes_from_the_link_header() {
        let next = |link: &str| next_page(&HeaderMap::from_iter([(LINK, link.parse().unwrap())]));
        let last = r#"<https://api.github.com/repositories/1/actions/runs?page=1>; rel="prev""#;
        let next_link =
            r#"<https://api.github.com/repositories/1/actions/runs?a=b%2Cc&page=3>; rel="next""#;
        assert_eq!(next(&format!("{last}, {next_link}")).unwrap(), "a=b%2Cc&page=3");
        assert_eq!(next(last), None);
        assert_eq!(next_page(&HeaderMap::new()), None);
    }

    #[tokio::test]
    async fn a_download_gives_the_end_of_a_large_file() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let text = "0123456789".repeat(100_000);
        let whole = text.clone();
        let with_range = async move |headers: HeaderMap| match headers.get(RANGE) {
            Some(range) => {
                let start = range.to_str().unwrap().strip_prefix("bytes=").unwrap();
                let start: usize = start.strip_suffix('-').unwrap().parse().unwrap();
                (StatusCode::PARTIAL_CONTENT, text[start..].to_owned())
            }
            None => (StatusCode::OK, text.clone()),
        };
        let router = Router::new()
            .route("/range", get(with_range))
            .route("/no-range", get(async move || whole))
            .route("/broken", get(async || StatusCode::FORBIDDEN));
        tokio::spawn(async move { axum::serve(listener, router).await });

        let github = GitHub::new(GitHubUrls::simulated(&url, &url));
        let download =
            async |path: &str, most| github.download_end(&format!("{url}{path}"), most).await;
        for path in ["range", "no-range"] {
            let end = download(path, 12).await.unwrap().unwrap();
            assert_eq!((&*end.bytes, end.truncated), (&b"890123456789"[..], true), "{path}");
            let all = download(path, 1_000_000).await.unwrap().unwrap();
            assert_eq!((all.bytes.len(), all.truncated), (1_000_000, false), "{path}");
        }
        assert!(download("nothing", 12).await.unwrap().is_none());
        let error = download("broken?secret", 12).await.err().unwrap();
        assert!(!error.to_string().contains("secret"), "{error}");
    }

    #[tokio::test]
    async fn an_unreachable_github_does_not_reveal_the_address() {
        let url = Url::parse("http://127.0.0.1:1").unwrap();
        let github = GitHub::new(GitHubUrls::simulated(&url, &url));
        let error = github.send(Auth::Nobody, Method::POST, "/secret-code", None).await;
        let error = error.unwrap_err();
        assert!(matches!(error, GitHubError::Unavailable(_)));
        assert!(!error.to_string().contains("secret-code"), "{error}");
    }
}
