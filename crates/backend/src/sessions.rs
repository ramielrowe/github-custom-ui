//! Who is signed in, and how the backend acts as them on GitHub.
//!
//! The browser gets a random cookie and never a token. Handlers take a [`SignedIn`] and call
//! GitHub through it.

use crate::{
    AppState,
    access::{self, Access},
    answers::Answer,
    api::{
        PERSON_HEADER,
        common::{Link, Person},
    },
    auth::cookies,
    error::{ApiError, ApiResult, ErrorCode},
    flights::Flights,
    github::{Auth, GitHubError, TokenError, Tokens, next_page},
    github_app::{GitHubApp, Owner},
};
use axum::{body::Bytes, extract::FromRequestParts, http::request::Parts};
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{Method, Response, StatusCode, header::ETAG};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

/// After this, people sign in again. It is well within the six months that a refresh token lasts.
pub const LIFETIME: TimeDelta = TimeDelta::days(30);

/// Tokens are refreshed this long before they expire, so that none expires on its way to GitHub.
const REFRESH_EARLY: TimeDelta = TimeDelta::minutes(5);

/// How long a request waits for GitHub when it can also go on without the answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// Someone who leaves the organization or the team gets signed out within this time, if GitHub answers.
const CHECK_ACCESS_EVERY: TimeDelta = TimeDelta::minutes(10);

/// The pause after a check to which GitHub gave no answer.
const RETRY_CHECK_AFTER: TimeDelta = TimeDelta::minutes(1);

/// While GitHub cannot say whether someone still has access, they can stay for this long.
const TRUST_LAST_CHECK: TimeDelta = TimeDelta::hours(1);

/// GitHub's code for a refresh token that was used, expired or revoked.
const BAD_REFRESH_TOKEN: &str = "bad_refresh_token";

/// Each running refresh holds a database connection while it waits for GitHub. This leaves most of
/// the connections for everything else.
const MOST_REFRESHES: usize = 4;

/// In bytes. Lists of a hundred large items stay below it.
const LARGEST_ANSWER: usize = 10 * 1024 * 1024;

/// The hash of a session's cookie.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SessionId(Vec<u8>);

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
    checked_at: DateTime<Utc>,
    next_check_at: DateTime<Utc>,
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
#[derive(Clone)]
pub struct SignedIn {
    pub person: Person,
    id: SessionId,
    pub(crate) state: AppState,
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
    /// Gives nobody for a request without a session, and for people who have lost their access.
    pub async fn find(state: &AppState, jar: &CookieJar) -> ApiResult<Option<Self>> {
        let Some(cookie) = cookies::session(state, jar) else { return Ok(None) };
        let id = SessionId::of(cookie);
        let Some(row) = load_row(state, &id).await? else { return Ok(None) };
        let account = Saved::open(state, &id, &row)?.content.person;
        let person = Person {
            id: account.id,
            login: account.login,
            avatar_url: Link::new(&account.avatar_url)
                .ok_or_else(|| ApiError::internal("a person's avatar is not a link"))?,
        };
        let signed_in = Self { person, id, state: state.clone() };
        Ok(signed_in.still_has_access(&row).await?.then_some(signed_in))
    }

    /// For work that goes on after the request was checked.
    pub async fn is_still_signed_in(&self) -> ApiResult<bool> {
        match load_row(&self.state, &self.id).await? {
            Some(row) => self.still_has_access(&row).await,
            None => Ok(false),
        }
    }

    async fn still_has_access(&self, row: &Row) -> ApiResult<bool> {
        let trusted = Utc::now() - row.checked_at < TRUST_LAST_CHECK;
        if trusted && Utc::now() < row.next_check_at {
            return Ok(true);
        }
        let check = check_access(self.state.clone(), self.id.clone());
        let check = self.state.access_checks.join(self.id.clone(), check);
        let result = if trusted {
            // The check goes on, and a later request sees its result.
            let too_slow = |_| Ok(true);
            tokio::time::timeout(PATIENCE, check).await.unwrap_or_else(too_slow)
        } else {
            check.await
        };
        match result {
            // There was nothing left to check with.
            Err(error) if error.code == ErrorCode::NotSignedIn => Ok(false),
            Err(_) if trusted => Ok(true),
            result => result,
        }
    }

    /// Calls GitHub's API as this person. GitHub decides what they can see and do. A redirect
    /// counts as an answer.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<Response> {
        self.send_unless(method, path, body, None).await
    }

    async fn send_unless(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> ApiResult<Response> {
        let github = &self.state.github;
        let token = token(&self.state, &self.id).await?;
        match github.send_unless(Auth::Bearer(&token), method.clone(), path, body, etag).await {
            Err(GitHubError::Unauthorized) => {}
            result => return Ok(result?),
        }
        // Another request may have refreshed the token while this one was on its way. GitHub did
        // nothing with a request that it did not authorize, so sending it again is safe.
        let token = replace(&self.state, &self.id, token).await?;
        match github.send_unless(Auth::Bearer(&token), method, path, body, etag).await {
            Err(GitHubError::Unauthorized) => {
                delete(&self.state, &self.id).await?;
                Err(ApiError::not_signed_in())
            }
            result => Ok(result?),
        }
    }

    /// Reads JSON, and follows GitHub when something has moved, such as a renamed repo.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> ApiResult<T> {
        Ok(self.get_page(path).await?.0)
    }

    /// Like `get`, for lists. Also gives the query of the next page, if there is one.
    pub async fn get_page<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> ApiResult<(T, Option<String>)> {
        let answer = self.fetch(path.to_owned()).await?;
        let data = serde_json::from_slice(&answer.body)
            .map_err(|error| GitHubError::Unexpected(error.to_string()))?;
        Ok((data, answer.next.clone()))
    }

    /// The path to try instead, when something has moved within the API. A repo that now belongs to
    /// someone else counts as not found, because this deployment serves one organization.
    pub async fn moved_to(&self, response: &Response) -> ApiResult<Option<String>> {
        #[derive(Deserialize)]
        struct Repo {
            owner: Owner,
        }
        let Some(path) = self.state.github.moved_to(response) else { return Ok(None) };
        // GitHub names a repo that moved by its ID.
        if let Some(rest) = path.strip_prefix("/repositories/") {
            let id = rest.split(['/', '?']).next().unwrap_or_default();
            let repo = self.send(Method::GET, &format!("/repositories/{id}"), None).await?;
            let repo: Repo = repo.json().await.map_err(GitHubError::from)?;
            if !repo.owner.login.eq_ignore_ascii_case(&self.state.settings.organization) {
                let message = "This repo belongs to someone else now";
                return Err(ApiError::new(ErrorCode::NotFound, message));
            }
        }
        Ok(Some(path))
    }

    /// Asks GitHub every time, and uses our copy only when GitHub says that it is still right for
    /// this person.
    async fn fetch(&self, mut path: String) -> ApiResult<Arc<Answer>> {
        let _permit = self.state.limits.request(self.person.id).await;
        for _ in 0..4 {
            let key = (self.id.clone(), path);
            let known = self.state.answers.get(&key);
            let etag = known.as_ref().and_then(|known| known.etag.as_deref());
            let response = self.send_unless(Method::GET, &key.1, None, etag).await?;
            if let Some(known) = known.filter(|_| response.status() == StatusCode::NOT_MODIFIED) {
                return Ok(known);
            }
            if let Some(new_path) = self.moved_to(&response).await? {
                path = new_path;
                continue;
            }
            if !response.status().is_success() {
                let status = response.status();
                return Err(ApiError::internal(format!("GitHub answered {status} without data")));
            }
            let etag = response.headers().get(ETAG).and_then(|etag| etag.to_str().ok());
            let etag = etag.map(str::to_owned);
            let next = next_page(response.headers());
            let body = read_all(response).await?;
            let answer = Arc::new(Answer { etag, next, body });
            self.state.answers.keep(key, &answer);
            return Ok(answer);
        }
        Err(ApiError::internal("GitHub redirected too many times"))
    }
}

async fn read_all(mut response: Response) -> ApiResult<Bytes> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(GitHubError::from)? {
        if body.len() + chunk.len() > LARGEST_ANSWER {
            let message = "GitHub's answer is too large. Ask for less at once";
            return Err(ApiError::new(ErrorCode::InvalidRequest, message));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.into())
}

/// Gives the person's access token, refreshed if it is about to expire.
async fn token(state: &AppState, id: &SessionId) -> ApiResult<String> {
    let saved = load(state, id).await?.ok_or_else(ApiError::not_signed_in)?;
    if saved.lasts(REFRESH_EARLY) {
        return Ok(saved.content.access_token);
    }
    let still_good = saved.lasts(TimeDelta::zero());
    let old = saved.content.access_token;
    if !still_good {
        return replace(state, id, old).await;
    }
    // The old token is good for a few more minutes, so trouble with the refresh can wait.
    match tokio::time::timeout(PATIENCE, replace(state, id, old.clone())).await {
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
async fn replace(state: &AppState, id: &SessionId, old: String) -> ApiResult<String> {
    state.refreshes.join(state, id, old).await
}

/// Asks GitHub again whether the person may use this deployment, and signs them out if not.
async fn check_access(state: AppState, id: SessionId) -> ApiResult<bool> {
    let now = Utc::now();
    let result = ask_for_access(&state, &id).await;
    let (checked_at, next_check_at) = match &result {
        Ok(true) => (Some(now), now + CHECK_ACCESS_EVERY),
        Ok(false) => return result,
        Err(error) if error.code == ErrorCode::NotSignedIn => return result,
        Err(error) => {
            let retry_at = error.retry_at.unwrap_or(now).min(now + CHECK_ACCESS_EVERY);
            (None, retry_at.max(now + RETRY_CHECK_AFTER))
        }
    };
    // A refresh can hold the lock for as long as GitHub takes. Waiting for it would use up the
    // database connections, so then a later request checks again.
    let saved = sqlx::query(
        "update sessions set checked_at = coalesce($2, checked_at), next_check_at = $3
         where id_hash = (select id_hash from sessions where id_hash = $1 for update skip locked)",
    )
    .bind(&id.0)
    .bind(checked_at)
    .bind(next_check_at)
    .execute(&state.database)
    .await;
    if let Err(error) = saved {
        tracing::warn!(%error, "could not save when someone's access was checked");
    }
    result
}

async fn ask_for_access(state: &AppState, id: &SessionId) -> ApiResult<bool> {
    let Some(app) = GitHubApp::load(state).await? else { return Ok(false) };
    let old = token(state, id).await?;
    let mut result = access::check(state, &app, &old).await;
    if matches!(result, Err(GitHubError::Unauthorized)) {
        let new = replace(state, id, old).await?;
        result = access::check(state, &app, &new).await;
    }
    match result {
        Ok(Access::Allowed) => Ok(true),
        Ok(refused) => {
            tracing::info!(?refused, "someone lost their access, so their session ends");
            // The answer is no, also when this fails. Then the next request asks again.
            if let Err(error) = end_session(state, id).await {
                tracing::warn!(%error, "could not end a session");
            }
            Ok(false)
        }
        Err(GitHubError::Unauthorized) => {
            delete(state, id).await?;
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

async fn load(state: &AppState, id: &SessionId) -> ApiResult<Option<Saved>> {
    let row = load_row(state, id).await?;
    row.map(|row| Saved::open(state, id, &row)).transpose()
}

async fn load_row(state: &AppState, id: &SessionId) -> ApiResult<Option<Row>> {
    let row = sqlx::query_as(
        "select * from sessions
         where id_hash = $1 and expires_at > now()",
    )
    .bind(&id.0)
    .fetch_optional(&state.database)
    .await?;
    Ok(row)
}

/// The refreshes that this copy of the backend is doing now, by session and old token. Requests that
/// wait for one take no database connection.
#[derive(Clone)]
pub struct Refreshes {
    running: Flights<(SessionId, String), String>,
    slots: Arc<Semaphore>,
}

impl Default for Refreshes {
    fn default() -> Self {
        Self { running: Flights::default(), slots: Arc::new(Semaphore::new(MOST_REFRESHES)) }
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

    /// GitHub accepts a refresh token once, so this has to run to its end.
    async fn join(&self, state: &AppState, id: &SessionId, old: String) -> ApiResult<String> {
        let (slots, state, key) = (self.slots.clone(), state.clone(), (id.clone(), old));
        let work = {
            let (id, old) = key.clone();
            async move {
                let _slot = slots.acquire().await.map_err(ApiError::internal)?;
                refresh(&state, &id, &old).await
            }
        };
        self.running.join(key, work).await
    }
}

/// The checks whether someone still has access that are under way. They give false if not.
pub type AccessChecks = Flights<SessionId, bool>;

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
        "select * from sessions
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
        "insert into sessions (id_hash, app_id, content, access_expires_at, expires_at,
            next_check_at)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(&id.0)
    .bind(app.id)
    .bind(new.seal(state, &id))
    .bind(new.access_expires_at)
    .bind(Utc::now() + LIFETIME)
    .bind(Utc::now() + CHECK_ACCESS_EVERY)
    .execute(&state.database)
    .await?;
    Ok(cookie)
}

/// Signs out: forgets the session, then asks GitHub to forget its token too.
pub async fn end(state: &AppState, jar: &CookieJar) -> ApiResult<()> {
    let Some(cookie) = cookies::session(state, jar) else { return Ok(()) };
    end_by_cookie(state, cookie).await
}

pub async fn end_by_cookie(state: &AppState, cookie: &str) -> ApiResult<()> {
    end_session(state, &SessionId::of(cookie)).await
}

async fn end_session(state: &AppState, id: &SessionId) -> ApiResult<()> {
    let Some(row) = delete(state, id).await? else { return Ok(()) };
    if let Ok(saved) = Saved::open(state, id, &row)
        && let Some(app) = GitHubApp::load(state).await?
    {
        app.revoke(state, &saved.content.access_token).await;
    }
    Ok(())
}

async fn delete(state: &AppState, id: &SessionId) -> ApiResult<Option<Row>> {
    let mut transaction = begin(state).await?;
    let row = sqlx::query_as("delete from sessions where id_hash = $1 returning *")
        .bind(&id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(lock_error)?;
    transaction.commit().await?;
    Ok(row)
}
