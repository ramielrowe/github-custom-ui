//! The GitHub App that the operator registered for this deployment.

use crate::{
    AppState,
    database::{self, Database, app::Row},
    error::ApiError,
    github::{Auth, GitHubError, TokenError, Tokens},
};
use anyhow::ensure;
use chrono::Utc;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

/// Has no `Debug`, because that would print secrets.
pub struct GitHubApp {
    pub id: i64,
    pub slug: String,
    pub client_id: String,
    pub client_secret: String,
    /// In PEM form.
    pub private_key: String,
    /// None if GitHub sends no webhooks.
    pub webhook_secret: Option<String>,
    pub organization: String,
    /// Stays the same when the organization gets another name.
    pub organization_id: i64,
    /// The organization had it installed when we last checked.
    pub installed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Database(#[from] database::Error),
    #[error("the saved GitHub App cannot be opened with this ENCRYPTION_KEY")]
    WrongKey,
}

impl From<AppError> for ApiError {
    fn from(error: AppError) -> Self {
        Self::internal(error)
    }
}

/// GitHub gives this once, for the code that it sends along after registration.
#[derive(Deserialize)]
pub struct Registration {
    pub id: i64,
    pub slug: String,
    pub client_id: String,
    pub client_secret: String,
    pub pem: String,
    pub webhook_secret: Option<String>,
    pub owner: Owner,
}

/// An organization, as GitHub describes it.
#[derive(Deserialize)]
pub struct Owner {
    pub id: i64,
    pub login: String,
}

impl GitHubApp {
    pub async fn load(state: &AppState) -> Result<Option<Self>, AppError> {
        let Some(row) = database::app::load(&state.database).await? else { return Ok(None) };
        let open =
            |place: &str, sealed: &[u8]| state.vault.open(place, sealed).ok_or(AppError::WrongKey);
        Ok(Some(Self {
            id: row.id,
            slug: row.slug,
            client_id: row.client_id,
            client_secret: open("app client secret", &row.client_secret)?,
            private_key: open("app private key", &row.private_key)?,
            webhook_secret: row
                .webhook_secret
                .map(|sealed| open("app webhook secret", &sealed))
                .transpose()?,
            organization: row.organization,
            organization_id: row.organization_id,
            installed: row.installed,
        }))
    }

    /// Gives false, and saves nothing, if there already is an app.
    pub async fn save(state: &AppState, new: &Registration) -> database::Result<bool> {
        let seal = |place: &str, secret: &str| state.vault.seal(place, secret);
        let row = Row {
            id: new.id,
            slug: new.slug.clone(),
            client_id: new.client_id.clone(),
            client_secret: seal("app client secret", &new.client_secret),
            private_key: seal("app private key", &new.pem),
            webhook_secret: new
                .webhook_secret
                .as_ref()
                .map(|secret| seal("app webhook secret", secret)),
            organization: new.owner.login.clone(),
            organization_id: new.owner.id,
            installed: false,
        };
        database::app::save(&state.database, &row).await
    }

    /// Forgets the app and signs everyone out. Gives the app's slug if there was one.
    pub async fn forget(database: &Database) -> database::Result<Option<String>> {
        database::app::delete(database).await
    }

    /// A token that proves to GitHub that we are the app. It lasts nine minutes.
    pub fn sign_token(&self) -> Result<String, jsonwebtoken::errors::Error> {
        let now = Utc::now().timestamp();
        // Issued a minute ago, in case GitHub's clock is behind ours.
        let claims = json!({ "iss": self.client_id, "iat": now - 60, "exp": now + 540 });
        let key = EncodingKey::from_rsa_pem(self.private_key.as_bytes())?;
        jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &key)
    }

    /// Checks that the app belongs to the organization in the settings, also when that got another
    /// name on GitHub since.
    pub async fn check_organization(&self, state: &AppState) -> anyhow::Result<()> {
        #[derive(Deserialize)]
        struct App {
            owner: Owner,
        }
        let wanted = &*state.settings.organization;
        if self.organization.eq_ignore_ascii_case(wanted) {
            return Ok(());
        }
        let token = self.sign_token()?;
        let app: App = state.github.get(Auth::Bearer(&token), "/app").await?;
        ensure!(
            app.owner.id == self.organization_id && app.owner.login.eq_ignore_ascii_case(wanted),
            "the saved GitHub App belongs to {}, but GITHUB_ORG is {wanted}. To start over, run \
             `backend forget-app`",
            app.owner.login
        );
        database::app::rename_organization(&state.database, &app.owner.login).await?;
        Ok(())
    }

    /// Asks GitHub whether the organization has installed the app, and remembers a yes.
    pub async fn check_installed(&mut self, state: &AppState) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct Installation {
            account: Owner,
        }
        let token = self.sign_token().map_err(ApiError::internal)?;
        let installations: Vec<Installation> =
            state.github.get(Auth::Bearer(&token), "/app/installations").await?;
        self.installed = installations.iter().any(|each| each.account.id == self.organization_id);
        if self.installed {
            database::app::set_installed(&state.database, self.id).await?;
        }
        Ok(self.installed)
    }

    /// Swaps a sign-in code or a refresh token for new tokens.
    pub async fn exchange(
        &self,
        state: &AppState,
        form: &[(&str, &str)],
    ) -> Result<Tokens, TokenError> {
        let app = [("client_id", &*self.client_id), ("client_secret", &*self.client_secret)];
        state.github.exchange(&[&app, form].concat()).await
    }

    /// Makes GitHub forget a person's token. Failing is only logged, because we have deleted our
    /// copy by then, and nobody else has one.
    pub async fn revoke(&self, state: &AppState, access_token: &str) {
        let path = format!("/applications/{}/token", self.client_id);
        let auth = Auth::Client(&self.client_id, &self.client_secret);
        let body = json!({ "access_token": access_token });
        match state.github.send(auth, Method::DELETE, &path, Some(&body)).await {
            Ok(_) => {}
            // GitHub does not know the token any more.
            Err(GitHubError::Refused { status, .. }) if matches!(status.as_u16(), 404 | 422) => {}
            Err(cause) => tracing::warn!(%cause, "could not revoke a token"),
        }
    }
}
