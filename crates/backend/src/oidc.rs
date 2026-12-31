//! Checks the tokens that GitHub Actions gives to a job, so that the job can prove which run it
//! belongs to.

use crate::{
    config::Settings,
    error::{ApiError, ApiResult, ErrorCode},
    github::GitHub,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, errors::ErrorKind, jwk::JwkSet};
use serde::Deserialize;
use std::{
    sync::{Arc, RwLock},
    time::Duration,
};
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
    /// The ID of the job, which GitHub also calls a check run.
    pub check_run_id: Option<String>,
}

#[derive(Default)]
struct Known {
    keys: RwLock<Option<(JwkSet, Instant)>>,
    /// Whoever loads the keys keeps this lock, so that the others wait for the same answer. Those whose
    /// key is known don't wait.
    asked_at: Mutex<Option<Instant>>,
}

/// GitHub's keys.
#[derive(Clone, Default)]
pub struct SigningKeys(Arc<Known>);

impl SigningKeys {
    /// Gives none if no keys are there, or only old ones. The inner option is about this key.
    fn known(&self, id: &str) -> Option<Option<DecodingKey>> {
        let keys = self.0.keys.read().expect("nothing panics with this lock");
        let (keys, _) = keys.as_ref().filter(|(_, loaded_at)| loaded_at.elapsed() < TRUST_KEYS)?;
        Some(keys.find(id).and_then(|key| DecodingKey::from_jwk(key).ok()))
    }

    async fn find(&self, github: &GitHub, id: &str) -> ApiResult<DecodingKey> {
        if let Some(Some(key)) = self.known(id) {
            return Ok(key);
        }
        let mut asked_at = self.0.asked_at.lock().await;
        // Someone else can have loaded it in the meantime.
        if let Some(Some(key)) = self.known(id) {
            return Ok(key);
        }
        if asked_at.is_none_or(|at| at.elapsed() >= LOAD_EVERY) {
            let loaded = github.signing_keys().await;
            *asked_at = Some(Instant::now());
            match loaded {
                Ok(keys) => {
                    let mut known = self.0.keys.write().expect("nothing panics with this lock");
                    *known = Some((keys, Instant::now()));
                }
                Err(cause) => tracing::warn!(%cause, "could not load GitHub's signing keys"),
            }
        }
        match self.known(id) {
            Some(key) => key.ok_or_else(refused),
            None => Err(ApiError::new(
                ErrorCode::GithubUnavailable,
                "GitHub's signing keys cannot be loaded. Try again",
            )),
        }
    }
}

fn refused() -> ApiError {
    ApiError::new(ErrorCode::NotSignedIn, "The token is not a valid one from GitHub Actions")
}

/// What a job can use its token for. A token for one purpose is refused for the others.
#[derive(Clone, Copy)]
pub enum Purpose {
    DeployCheck,
    LiveData,
}

/// The addresses under which jobs can reach this deployment. A token has to be meant for one of them.
fn audiences(settings: &Settings, purpose: Purpose) -> Vec<String> {
    let path = match purpose {
        Purpose::DeployCheck => "",
        Purpose::LiveData => "/live-data",
    };
    let addresses = [Some(&settings.public_url), settings.webhook_url.as_ref()];
    let origins = addresses.into_iter().flatten().map(|url| url.origin().ascii_serialization());
    origins.map(|origin| origin + path).collect()
}

pub async fn verify(
    keys: &SigningKeys,
    github: &GitHub,
    settings: &Settings,
    purpose: Purpose,
    token: &str,
) -> ApiResult<Claims> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| refused())?;
    let id = header.kid.filter(|_| header.alg == Algorithm::RS256).ok_or_else(refused)?;
    let key = keys.find(github, &id).await?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.set_issuer(&[&github.urls.oidc]);
    validation.set_audience(&audiences(settings, purpose));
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
