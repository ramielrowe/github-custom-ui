//! Checks the tokens that GitHub Actions gives to a job, so that the job can prove which run it
//! belongs to.

use crate::{
    config::Settings,
    error::{ApiError, ApiResult, ErrorCode},
    github::GitHub,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, errors::ErrorKind, jwk::JwkSet};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

/// Keys that GitHub takes back stay good here for this long.
const TRUST_KEYS: Duration = Duration::from_secs(60 * 60);

/// Anyone can send a token with a made-up key. That must not lead to a request each time.
const LOAD_EVERY: Duration = Duration::from_secs(10);

/// What a token says about its job. GitHub writes all of these as text. The subject is left out,
/// because repos can choose its form, and the other claims say the same.
#[derive(Debug, Deserialize)]
pub struct Claims {
    /// Different for each token.
    pub jti: String,
    pub repository: String,
    pub repository_id: String,
    pub r#ref: String,
    /// Such as `acme/web/.github/workflows/deploy.yml@refs/heads/main`.
    pub workflow_ref: String,
    pub event_name: String,
    pub run_id: String,
    pub run_attempt: String,
    pub environment: Option<String>,
}

#[derive(Default)]
struct Known {
    keys: Option<(JwkSet, Instant)>,
    asked_at: Option<Instant>,
}

/// GitHub's keys. Whoever loads them keeps the lock, so that the others wait for the same answer.
#[derive(Clone, Default)]
pub struct SigningKeys(Arc<Mutex<Known>>);

impl SigningKeys {
    async fn find(&self, github: &GitHub, id: &str) -> ApiResult<DecodingKey> {
        let mut known = self.0.lock().await;
        let find = |known: &Known| {
            let (keys, loaded_at) = known.keys.as_ref()?;
            let key = keys.find(id).filter(|_| loaded_at.elapsed() < TRUST_KEYS)?;
            DecodingKey::from_jwk(key).ok()
        };
        if let Some(key) = find(&known) {
            return Ok(key);
        }
        if known.asked_at.is_none_or(|at| at.elapsed() >= LOAD_EVERY) {
            known.asked_at = Some(Instant::now());
            match github.signing_keys().await {
                Ok(keys) => known.keys = Some((keys, Instant::now())),
                Err(cause) => tracing::warn!(%cause, "could not load GitHub's signing keys"),
            }
        }
        match &known.keys {
            Some((_, loaded_at)) if loaded_at.elapsed() < TRUST_KEYS => {
                find(&known).ok_or_else(refused)
            }
            _ => Err(ApiError::new(
                ErrorCode::GithubUnavailable,
                "GitHub's signing keys cannot be loaded. Try again",
            )),
        }
    }
}

fn refused() -> ApiError {
    ApiError::new(ErrorCode::NotSignedIn, "The token is not a valid one from GitHub Actions")
}

/// The addresses under which jobs can reach this deployment. A token has to be meant for one of them.
fn audiences(settings: &Settings) -> Vec<String> {
    let addresses = [Some(&settings.public_url), settings.webhook_url.as_ref()];
    addresses.into_iter().flatten().map(|url| url.origin().ascii_serialization()).collect()
}

pub async fn verify(
    keys: &SigningKeys,
    github: &GitHub,
    settings: &Settings,
    token: &str,
) -> ApiResult<Claims> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| refused())?;
    let id = header.kid.filter(|_| header.alg == Algorithm::RS256).ok_or_else(refused)?;
    let key = keys.find(github, &id).await?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.set_issuer(&[&github.urls.oidc]);
    validation.set_audience(&audiences(settings));
    validation.validate_nbf = true;
    validation.leeway = 30;
    let token = jsonwebtoken::decode(token, &key, &validation);
    token.map(|token| token.claims).map_err(|cause| {
        // The cause names what is wrong, but holds nothing of the token.
        tracing::info!(%cause, "a job's token was refused");
        if *cause.kind() == ErrorKind::InvalidAudience {
            let message = "The token is for another address. Give the step the address that this \
                           server has in PUBLIC_URL or WEBHOOK_URL";
            return ApiError::new(ErrorCode::NotSignedIn, message);
        }
        refused()
    })
}
