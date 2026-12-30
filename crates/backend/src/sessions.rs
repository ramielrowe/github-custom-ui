//! Who is signed in, and how the backend acts as them on GitHub.
//!
//! The browser gets a random cookie and never a token. Handlers take a [`SignedIn`] and call
//! GitHub through it.

use crate::{
    AppState,
    api::common::{Link, Person},
    auth::cookies,
    error::{ApiError, ApiResult},
    github::{Auth, GitHubError, TokenError, Tokens},
    github_app::GitHubApp,
};
use axum::{extract::FromRequestParts, http::request::Parts};
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{Method, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// After this, people sign in again. It is well within the six months that a refresh token lasts.
pub const LIFETIME: TimeDelta = TimeDelta::days(30);

/// Tokens are refreshed this long before they expire, so that none expires on its way to GitHub.
const REFRESH_EARLY: TimeDelta = TimeDelta::minutes(5);

/// GitHub's code for a refresh token that was used, expired or revoked.
const BAD_REFRESH_TOKEN: &str = "bad_refresh_token";

/// The hash of a session's cookie.
#[derive(Clone)]
struct SessionId(Vec<u8>);

impl SessionId {
    fn of(cookie: &str) -> Self {
        Self(Sha256::digest(cookie).to_vec())
    }

    /// Ties an encrypted token to its session.
    fn place(&self, token: &str) -> String {
        format!("{token} token of session {}", URL_SAFE_NO_PAD.encode(&self.0))
    }
}

/// The person who sent a request. As a handler's argument, it refuses requests without a session.
pub struct SignedIn {
    pub person: Person,
    id: SessionId,
    state: AppState,
}

#[derive(sqlx::FromRow)]
struct TokenRow {
    access_token: Vec<u8>,
    access_expires_at: Option<DateTime<Utc>>,
    refresh_token: Option<Vec<u8>>,
}

struct SavedTokens {
    access: String,
    access_expires_at: Option<DateTime<Utc>>,
    refresh: Option<String>,
}

impl SavedTokens {
    fn lasts(&self, at_least: TimeDelta) -> bool {
        self.access_expires_at.is_none_or(|expires_at| expires_at > Utc::now() + at_least)
    }
}

const SELECT_TOKENS: &str = "select access_token, access_expires_at, refresh_token
    from sessions where id_hash = $1 and expires_at > now()";

impl FromRequestParts<AppState> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let jar = CookieJar::from_headers(&parts.headers);
        Self::find(state, &jar).await?.ok_or_else(ApiError::not_signed_in)
    }
}

impl SignedIn {
    pub async fn find(state: &AppState, jar: &CookieJar) -> ApiResult<Option<Self>> {
        let Some(cookie) = cookies::session(state, jar) else { return Ok(None) };
        let id = SessionId::of(cookie);
        let row: Option<(i64, String, String)> = sqlx::query_as(
            "select person_id, login, avatar_url from sessions
             where id_hash = $1 and expires_at > now()",
        )
        .bind(&id.0)
        .fetch_optional(&state.database)
        .await?;
        let Some((person_id, login, avatar_url)) = row else { return Ok(None) };
        let person = Person {
            id: person_id.unsigned_abs(),
            login,
            avatar_url: Link::new(&avatar_url)
                .ok_or_else(|| ApiError::internal("a saved avatar is not a link"))?,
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

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> ApiResult<T> {
        let response = self.send(Method::GET, path, None).await?;
        Ok(response.json().await.map_err(GitHubError::from)?)
    }

    async fn token(&self) -> ApiResult<String> {
        let row = sqlx::query_as(SELECT_TOKENS).bind(&self.id.0);
        let row = row.fetch_optional(&self.state.database).await?;
        let tokens = open(&self.state, &self.id, row.ok_or_else(ApiError::not_signed_in)?)?;
        if tokens.lasts(REFRESH_EARLY) {
            return Ok(tokens.access);
        }
        self.replace(tokens.access).await
    }

    /// Gives a newer access token than `old`.
    async fn replace(&self, old: String) -> ApiResult<String> {
        // GitHub accepts a refresh token once. This runs to its end even when the browser goes away
        // and the request is dropped, or the new tokens would be lost.
        let refresh = refresh(self.state.clone(), self.id.clone(), old);
        tokio::spawn(refresh).await.map_err(ApiError::internal)?
    }
}

fn open(state: &AppState, id: &SessionId, row: TokenRow) -> ApiResult<SavedTokens> {
    let open = |token: &str, sealed: &[u8]| {
        let wrong_key = || ApiError::internal("a saved token cannot be opened");
        state.vault.open(&id.place(token), sealed).ok_or_else(wrong_key)
    };
    Ok(SavedTokens {
        access: open("access", &row.access_token)?,
        access_expires_at: row.access_expires_at,
        refresh: row.refresh_token.map(|sealed| open("refresh", &sealed)).transpose()?,
    })
}

async fn refresh(state: AppState, id: SessionId, old: String) -> ApiResult<String> {
    // The app is loaded first, so that this never waits for a second connection with the lock held.
    let app = GitHubApp::load(&state).await?.ok_or_else(ApiError::not_signed_in)?;

    // The lock on the row makes other requests wait, also those in other copies of the backend.
    let mut transaction = state.database.begin().await?;
    let row = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT_TOKENS} for update")))
        .bind(&id.0)
        .fetch_optional(&mut *transaction)
        .await?;
    let saved = open(&state, &id, row.ok_or_else(ApiError::not_signed_in)?)?;
    if saved.access != old {
        return Ok(saved.access);
    }

    let form = |token| [("grant_type", "refresh_token"), ("refresh_token", token)];
    let result = match &saved.refresh {
        Some(token) => app.exchange(&state, &form(token)).await,
        None => Err(TokenError::Refused(BAD_REFRESH_TOKEN.into())),
    };
    match result {
        Ok(new) => {
            sqlx::query(
                "update sessions
                 set access_token = $2, access_expires_at = $3, refresh_token = $4
                 where id_hash = $1",
            )
            .bind(&id.0)
            .bind(state.vault.seal(&id.place("access"), &new.access_token))
            .bind(expiry(&new))
            .bind(seal_refresh(&state, &id, &new))
            .execute(&mut *transaction)
            .await?;
            transaction.commit().await?;
            Ok(new.access_token)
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
        // The old token may still work for a few minutes.
        Err(TokenError::GitHub(_)) if saved.lasts(TimeDelta::zero()) => Ok(old),
        Err(TokenError::GitHub(error)) => Err(error.into()),
    }
}

fn expiry(tokens: &Tokens) -> Option<DateTime<Utc>> {
    tokens.expires_in.map(|seconds| Utc::now() + TimeDelta::seconds(seconds.clamp(0, 31_536_000)))
}

fn seal_refresh(state: &AppState, id: &SessionId, tokens: &Tokens) -> Option<Vec<u8>> {
    let token = tokens.refresh_token.as_ref()?;
    Some(state.vault.seal(&id.place("refresh"), token))
}

/// Starts a session and gives the text for its cookie.
pub async fn create(state: &AppState, person: &NewPerson, tokens: &Tokens) -> ApiResult<String> {
    let cookie = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let id = SessionId::of(&cookie);
    sqlx::query("delete from sessions where expires_at < now()").execute(&state.database).await?;
    sqlx::query(
        "insert into sessions (id_hash, person_id, login, avatar_url, access_token,
            access_expires_at, refresh_token, expires_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(&id.0)
    .bind(person.id)
    .bind(&person.login)
    .bind(&person.avatar_url)
    .bind(state.vault.seal(&id.place("access"), &tokens.access_token))
    .bind(expiry(tokens))
    .bind(seal_refresh(state, &id, tokens))
    .bind(Utc::now() + LIFETIME)
    .execute(&state.database)
    .await?;
    Ok(cookie)
}

/// GitHub's description of a person.
#[derive(serde::Deserialize)]
pub struct NewPerson {
    pub id: i64,
    pub login: String,
    pub avatar_url: String,
}

/// Signs out: forgets the session, then asks GitHub to forget its token too.
pub async fn end(state: &AppState, jar: &CookieJar) -> ApiResult<()> {
    let Some(cookie) = cookies::session(state, jar) else { return Ok(()) };
    let id = SessionId::of(cookie);
    let Some(row) = delete(state, &id).await? else { return Ok(()) };
    if let Ok(tokens) = open(state, &id, row)
        && let Some(app) = GitHubApp::load(state).await?
    {
        app.revoke(state, &tokens.access).await;
    }
    Ok(())
}

async fn delete(state: &AppState, id: &SessionId) -> Result<Option<TokenRow>, sqlx::Error> {
    sqlx::query_as(
        "delete from sessions where id_hash = $1
         returning access_token, access_expires_at, refresh_token",
    )
    .bind(&id.0)
    .fetch_optional(&state.database)
    .await
}
