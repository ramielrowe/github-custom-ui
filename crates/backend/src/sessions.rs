//! Who is signed in, and how the backend acts as them on GitHub.
//!
//! The browser gets a random cookie and never a token. Handlers take a [`SignedIn`] and call
//! GitHub through it.

use crate::{
    AppState,
    api::{
        PERSON_HEADER,
        common::{Link, Person},
    },
    auth::cookies,
    error::{ApiError, ApiResult, ErrorCode},
    github::{Auth, GitHubError, TokenError, Tokens},
    github_app::GitHubApp,
};
use axum::{extract::FromRequestParts, http::request::Parts};
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use reqwest::{Method, Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

/// After this, people sign in again. It is well within the six months that a refresh token lasts.
pub const LIFETIME: TimeDelta = TimeDelta::days(30);

/// Tokens are refreshed this long before they expire, so that none expires on its way to GitHub.
const REFRESH_EARLY: TimeDelta = TimeDelta::minutes(5);

/// How long a request waits for a new token while the old one still works.
const REFRESH_PATIENCE: Duration = Duration::from_secs(2);

/// GitHub's code for a refresh token that was used, expired or revoked.
const BAD_REFRESH_TOKEN: &str = "bad_refresh_token";

/// Each running refresh holds a database connection while it waits for GitHub. This leaves most of
/// the connections for everything else.
const MOST_REFRESHES: usize = 4;

/// The hash of a session's cookie.
#[derive(Clone, PartialEq, Eq, Hash)]
struct SessionId(Vec<u8>);

impl SessionId {
    fn of(cookie: &str) -> Self {
        Self(Sha256::digest(cookie).to_vec())
    }

    /// Ties the encrypted content to its session.
    fn place(&self) -> String {
        format!("session {}", URL_SAFE_NO_PAD.encode(&self.0))
    }
}

/// GitHub's description of a person.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: u64,
    pub login: String,
    pub avatar_url: String,
}

/// What the database keeps encrypted.
#[derive(Serialize, Deserialize)]
struct Content {
    person: Account,
    access_token: String,
    refresh_token: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    content: Vec<u8>,
    access_expires_at: Option<DateTime<Utc>>,
}

struct Saved {
    content: Content,
    access_expires_at: Option<DateTime<Utc>>,
}

impl Saved {
    fn open(state: &AppState, id: &SessionId, row: &Row) -> ApiResult<Self> {
        let content = state.vault.open(&id.place(), &row.content);
        let content = content.ok_or_else(|| ApiError::internal("a session cannot be opened"))?;
        let content = serde_json::from_str(&content).map_err(ApiError::internal)?;
        Ok(Self { content, access_expires_at: row.access_expires_at })
    }

    fn new(person: Account, tokens: Tokens) -> Self {
        let lifetime = |seconds: i64| TimeDelta::seconds(seconds.clamp(0, 365 * 24 * 60 * 60));
        Self {
            access_expires_at: tokens.expires_in.map(|seconds| Utc::now() + lifetime(seconds)),
            content: Content {
                person,
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
            },
        }
    }

    fn seal(&self, state: &AppState, id: &SessionId) -> Vec<u8> {
        let content = serde_json::to_string(&self.content).expect("plain data");
        state.vault.seal(&id.place(), &content)
    }

    fn lasts(&self, at_least: TimeDelta) -> bool {
        self.access_expires_at.is_none_or(|expires_at| expires_at > Utc::now() + at_least)
    }
}

/// The person who sent a request. As a handler's argument, it refuses requests without a session, and
/// from a page that shows someone else.
pub struct SignedIn {
    pub person: Person,
    id: SessionId,
    state: AppState,
}

impl FromRequestParts<AppState> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let jar = CookieJar::from_headers(&parts.headers);
        let signed_in = Self::find(state, &jar).await?.ok_or_else(ApiError::not_signed_in)?;
        let expected = parts.headers.get(PERSON_HEADER);
        if expected.is_some_and(|id| *id != signed_in.person.id.to_string()) {
            let message = "Someone else is signed in now. Check who you are and try again";
            return Err(ApiError::new(ErrorCode::PersonChanged, message));
        }
        if expected.is_none() && parts.method != Method::GET {
            let message = format!("Requests that change something need the header {PERSON_HEADER}");
            return Err(ApiError::new(ErrorCode::InvalidRequest, message));
        }
        Ok(signed_in)
    }
}

impl SignedIn {
    pub async fn find(state: &AppState, jar: &CookieJar) -> ApiResult<Option<Self>> {
        let Some(cookie) = cookies::session(state, jar) else { return Ok(None) };
        let id = SessionId::of(cookie);
        let Some(saved) = load(state, &id).await? else { return Ok(None) };
        let account = saved.content.person;
        let person = Person {
            id: account.id,
            login: account.login,
            avatar_url: Link::new(&account.avatar_url)
                .ok_or_else(|| ApiError::internal("a person's avatar is not a link"))?,
        };
        Ok(Some(Self { person, id, state: state.clone() }))
    }

    /// Calls GitHub's API as this person. GitHub decides what they can see and do. A redirect
    /// counts as an answer.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<Response> {
        let github = &self.state.github;
        let token = self.token().await?;
        match github.send(Auth::Bearer(&token), method.clone(), path, body).await {
            Err(GitHubError::Unauthorized) => {}
            result => return Ok(result?),
        }
        // Another request may have refreshed the token while this one was on its way. GitHub did
        // nothing with a request that it did not authorize, so sending it again is safe.
        let token = self.replace(token).await?;
        match github.send(Auth::Bearer(&token), method, path, body).await {
            Err(GitHubError::Unauthorized) => {
                delete(&self.state, &self.id).await?;
                Err(ApiError::not_signed_in())
            }
            result => Ok(result?),
        }
    }

    /// Reads JSON, and follows GitHub when something has moved, such as a renamed repo.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> ApiResult<T> {
        let mut response = self.send(Method::GET, path, None).await?;
        for _ in 0..3 {
            let Some(path) = self.state.github.moved_to(&response) else { break };
            response = self.send(Method::GET, &path, None).await?;
        }
        if !response.status().is_success() {
            let status = response.status();
            return Err(ApiError::internal(format!("GitHub answered {status} instead of data")));
        }
        Ok(response.json().await.map_err(GitHubError::from)?)
    }

    async fn token(&self) -> ApiResult<String> {
        let saved = load(&self.state, &self.id).await?.ok_or_else(ApiError::not_signed_in)?;
        if saved.lasts(REFRESH_EARLY) {
            return Ok(saved.content.access_token);
        }
        let still_good = saved.lasts(TimeDelta::zero());
        let old = saved.content.access_token;
        if !still_good {
            return self.replace(old).await;
        }
        // The old token is good for a few more minutes, so trouble with the refresh can wait.
        match tokio::time::timeout(REFRESH_PATIENCE, self.replace(old.clone())).await {
            Ok(Err(error))
                if !matches!(error.code, ErrorCode::GithubUnavailable | ErrorCode::RateLimited) =>
            {
                Err(error)
            }
            Ok(Ok(new)) => Ok(new),
            Ok(Err(_)) | Err(_) => Ok(old),
        }
    }

    /// Gives a newer access token than `old`.
    async fn replace(&self, old: String) -> ApiResult<String> {
        self.state.refreshes.join(&self.state, &self.id, old).await
    }
}

async fn load(state: &AppState, id: &SessionId) -> ApiResult<Option<Saved>> {
    let row: Option<Row> = sqlx::query_as(
        "select content, access_expires_at from sessions
         where id_hash = $1 and expires_at > now()",
    )
    .bind(&id.0)
    .fetch_optional(&state.database)
    .await?;
    row.map(|row| Saved::open(state, id, &row)).transpose()
}

type Refresh = Shared<BoxFuture<'static, ApiResult<String>>>;

/// The refreshes that this copy of the backend is doing now, by session and old token. Requests that
/// need the same one share its result, also when it fails, and take no database connection.
#[derive(Clone)]
pub struct Refreshes {
    running: Arc<Mutex<HashMap<(SessionId, String), Refresh>>>,
    slots: Arc<Semaphore>,
}

impl Default for Refreshes {
    fn default() -> Self {
        Self { running: Arc::default(), slots: Arc::new(Semaphore::new(MOST_REFRESHES)) }
    }
}

impl Refreshes {
    /// Waits for the running ones, before the backend stops.
    pub async fn finish(&self) {
        let all = self.slots.acquire_many(MOST_REFRESHES as u32);
        if tokio::time::timeout(Duration::from_secs(12), all).await.is_err() {
            tracing::warn!("stopping while tokens are refreshed, so some people may be signed out");
        }
    }

    async fn join(&self, state: &AppState, id: &SessionId, old: String) -> ApiResult<String> {
        let key = (id.clone(), old);
        let refresh = {
            let mut running = self.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            running.entry(key.clone()).or_insert_with(|| self.start(state.clone(), key)).clone()
        };
        refresh.await
    }

    /// GitHub accepts a refresh token once. This runs to its end even when the browser goes away and
    /// the request is dropped, or the new tokens would be lost.
    fn start(&self, state: AppState, key: (SessionId, String)) -> Refresh {
        let this = self.clone();
        let task = tokio::spawn(async move {
            let running = Running { refreshes: this, key };
            let _slot = running.refreshes.slots.acquire().await.map_err(ApiError::internal)?;
            refresh(&state, &running.key.0, &running.key.1).await
        });
        task.map(|result| result.unwrap_or_else(|panic| Err(ApiError::internal(panic))))
            .boxed()
            .shared()
    }
}

/// Takes a refresh off the list when it ends, also after a panic.
struct Running {
    refreshes: Refreshes,
    key: (SessionId, String),
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running =
            self.refreshes.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        running.remove(&self.key);
    }
}

/// Starts a transaction that locks a session. A copy of the backend that loses its power or network
/// in the middle must not lock others out for long.
async fn begin(state: &AppState) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut transaction = state.database.begin().await?;
    // The first is longer than GitHub gets to answer, and the second is how long others wait.
    sqlx::query(
        "select set_config('idle_in_transaction_session_timeout', '20s', true),
                set_config('lock_timeout', '15s', true)",
    )
    .execute(&mut *transaction)
    .await?;
    Ok(transaction)
}

/// Another copy of the backend is refreshing the token and does not get done. That is most likely
/// because of GitHub, and it passes.
fn lock_error(error: sqlx::Error) -> ApiError {
    const LOCK_NOT_AVAILABLE: &str = "55P03";
    let code = error.as_database_error().and_then(|error| error.code());
    if code.as_deref() == Some(LOCK_NOT_AVAILABLE) {
        return ApiError::new(ErrorCode::GithubUnavailable, "GitHub is slow. Try again");
    }
    error.into()
}

async fn refresh(state: &AppState, id: &SessionId, old: &str) -> ApiResult<String> {
    // The app is loaded first, so that this never waits for a second connection with the lock held.
    let app = GitHubApp::load(state).await?.ok_or_else(ApiError::not_signed_in)?;

    // The lock on the row makes other copies of the backend wait.
    let mut transaction = begin(state).await?;
    let row: Option<Row> = sqlx::query_as(
        "select content, access_expires_at from sessions
         where id_hash = $1 and expires_at > now() for update",
    )
    .bind(&id.0)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(lock_error)?;
    let saved = Saved::open(state, id, &row.ok_or_else(ApiError::not_signed_in)?)?;
    if saved.content.access_token != old {
        return Ok(saved.content.access_token);
    }

    let form = |token| [("grant_type", "refresh_token"), ("refresh_token", token)];
    let result = match &saved.content.refresh_token {
        Some(token) => app.exchange(state, &form(token)).await,
        None => Err(TokenError::Refused(BAD_REFRESH_TOKEN.into())),
    };
    match result {
        Ok(tokens) => {
            let new = Saved::new(saved.content.person, tokens);
            sqlx::query(
                "update sessions set content = $2, access_expires_at = $3 where id_hash = $1",
            )
            .bind(&id.0)
            .bind(new.seal(state, id))
            .bind(new.access_expires_at)
            .execute(&mut *transaction)
            .await?;
            transaction.commit().await?;
            Ok(new.content.access_token)
        }
        Err(TokenError::Refused(code)) if code == BAD_REFRESH_TOKEN => {
            sqlx::query("delete from sessions where id_hash = $1")
                .bind(&id.0)
                .execute(&mut *transaction)
                .await?;
            transaction.commit().await?;
            Err(ApiError::not_signed_in())
        }
        // The operator can fix this, so the session stays.
        Err(error @ TokenError::Refused(_)) => Err(ApiError::internal(error)),
        Err(TokenError::GitHub(error)) => Err(error.into()),
    }
}

/// Starts a session and gives the text for its cookie.
pub async fn create(
    state: &AppState,
    app: &GitHubApp,
    person: Account,
    tokens: Tokens,
) -> ApiResult<String> {
    let cookie = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let id = SessionId::of(&cookie);
    let new = Saved::new(person, tokens);
    sqlx::query("delete from sessions where expires_at < now()").execute(&state.database).await?;
    sqlx::query(
        "insert into sessions (id_hash, app_id, content, access_expires_at, expires_at)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(&id.0)
    .bind(app.id)
    .bind(new.seal(state, &id))
    .bind(new.access_expires_at)
    .bind(Utc::now() + LIFETIME)
    .execute(&state.database)
    .await?;
    Ok(cookie)
}

/// Signs out: forgets the session, then asks GitHub to forget its token too.
pub async fn end(state: &AppState, jar: &CookieJar) -> ApiResult<()> {
    let Some(cookie) = cookies::session(state, jar) else { return Ok(()) };
    let id = SessionId::of(cookie);
    let Some(row) = delete(state, &id).await? else { return Ok(()) };
    if let Ok(saved) = Saved::open(state, &id, &row)
        && let Some(app) = GitHubApp::load(state).await?
    {
        app.revoke(state, &saved.content.access_token).await;
    }
    Ok(())
}

async fn delete(state: &AppState, id: &SessionId) -> ApiResult<Option<Row>> {
    let mut transaction = begin(state).await?;
    let row = sqlx::query_as(
        "delete from sessions where id_hash = $1 returning content, access_expires_at",
    )
    .bind(&id.0)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(lock_error)?;
    transaction.commit().await?;
    Ok(row)
}
