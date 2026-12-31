//! What workflow jobs publish while they run, such as how many tests have passed. A job proves with
//! GitHub's token which one it is, and gets a pass that can only write its own data.
//!
//! Any script in a job can publish anything. So this is only for showing, and nothing may decide
//! about access or approvals with it.

mod store;

use crate::{
    AppState,
    api::{common::RepoRef, live_data::LiveValue, signals::ChangeSignal},
    database::Database,
    error::{ApiError, ApiResult, ErrorCode},
    extract::bearer,
    live::{self, Change},
    oidc::{self, Claims, Purpose},
};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, StatusCode},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use moka::sync::Cache;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use store::Store;
use tokio::time::{Instant, sleep, timeout};

/// The place for which a pass is sealed. Nothing else that the backend seals opens as a pass.
const PASS: &str = "live-data pass";

/// GitHub's own runners stop a job after this time. Longer jobs get another pass.
const PASS_LASTS: TimeDelta = TimeDelta::hours(6);

const LARGEST_VALUE: usize = 16 * 1024;
const LONGEST_NAME: usize = 64;
/// One update can have several values.
const LARGEST_UPDATE: usize = 64 * 1024;

/// A job sends an update at once. Unfinished ones would pile up otherwise.
const PATIENCE: Duration = Duration::from_secs(5);

/// How many updates a job can send each second for a long time, and at once.
const RATE: f64 = 10.0;
const BURST: f64 = 100.0;

/// Pages hear about a run once in this time, however many jobs publish.
const TELL_EVERY: Duration = Duration::from_millis(500);

/// Someone who loses access to a repo can still read its live data for this long.
const TRUST_ACCESS: Duration = Duration::from_secs(60);

/// One attempt of a run. The IDs come from GitHub's token, or from a check of the person's access.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Attempt {
    pub repo_id: u64,
    pub run_id: u64,
    pub attempt: u64,
}

/// What a pass says. Only the backend can write or read one.
#[derive(Serialize, Deserialize)]
struct Job {
    repo_id: u64,
    /// Only for telling pages. The repo can have another name by now.
    repo: RepoRef,
    run_id: u64,
    attempt: u64,
    id: u64,
    until: DateTime<Utc>,
}

struct Allowance {
    left: f64,
    counted_at: Instant,
}

#[derive(Clone)]
pub struct LiveData {
    store: Store,
    /// By the ID of the job. Each copy of the backend counts for itself.
    allowances: Cache<u64, Arc<Mutex<Allowance>>>,
    /// The runs about which pages will hear in a moment.
    waiting: Arc<Mutex<HashSet<Attempt>>>,
    /// The IDs of repos, by person and name in lowercase.
    pub visible_repos: Cache<(u64, String), u64>,
}

impl LiveData {
    pub fn new(database: &Database, redis: Option<&redis::Client>) -> Self {
        Self {
            store: Store::new(database, redis),
            allowances: Cache::builder()
                .max_capacity(100_000)
                .time_to_idle(Duration::from_secs(10 * 60))
                .build(),
            waiting: Arc::default(),
            visible_repos: Cache::builder()
                .max_capacity(100_000)
                .time_to_live(TRUST_ACCESS)
                .build(),
        }
    }

    pub async fn read(&self, attempt: Attempt) -> ApiResult<Vec<LiveValue>> {
        self.store.read(attempt).await
    }

    /// Whether the job may send another update now.
    fn allow(&self, job: u64) -> bool {
        let full = || Arc::new(Mutex::new(Allowance { left: BURST, counted_at: Instant::now() }));
        let allowance = self.allowances.get_with(job, full);
        let mut allowance = allowance.lock().expect("nothing panics with this lock");
        let more = allowance.counted_at.elapsed().as_secs_f64() * RATE;
        allowance.left = (allowance.left + more).min(BURST);
        allowance.counted_at = Instant::now();
        let is_allowed = allowance.left >= 1.0;
        if is_allowed {
            allowance.left -= 1.0;
        }
        is_allowed
    }

    /// Tells pages in a moment, together with what other jobs of the run publish until then.
    fn tell(&self, database: &Database, job: &Job) {
        let attempt = job.attempt();
        if !self.waiting.lock().expect("nothing panics with this lock").insert(attempt) {
            return;
        }
        let (waiting, database) = (self.waiting.clone(), database.clone());
        let signal = ChangeSignal::LiveData { repo: job.repo.clone(), run_id: job.run_id };
        let change = Change { repo_id: Some(job.repo_id), signal };
        tokio::spawn(async move {
            sleep(TELL_EVERY).await;
            // Before the message, so that an update that comes now is not forgotten.
            waiting.lock().expect("nothing panics with this lock").remove(&attempt);
            if let Err(error) = live::publish(&database, &change).await {
                tracing::warn!(%error, "pages did not hear about live data");
            }
        });
    }
}

impl Job {
    fn from_claims(claims: &Claims, organization: &str) -> ApiResult<Self> {
        // GitHub signs tokens for every repo that there is.
        let ours = claims
            .repository
            .split_once('/')
            .filter(|(owner, _)| owner.eq_ignore_ascii_case(organization));
        let Some((owner, name)) = ours else {
            let message = format!("Only repos of {organization} can publish live data here");
            return Err(ApiError::new(ErrorCode::Forbidden, message));
        };
        let read = || {
            Some(Self {
                repo_id: claims.repository_id.parse().ok()?,
                repo: RepoRef {
                    owner: owner.to_owned().try_into().ok()?,
                    name: name.to_owned().try_into().ok()?,
                },
                run_id: claims.run_id.parse().ok()?,
                attempt: claims.run_attempt.parse().ok()?,
                id: claims.check_run_id.as_ref()?.parse().ok()?,
                until: Utc::now() + PASS_LASTS,
            })
        };
        read().ok_or_else(|| ApiError::new(ErrorCode::Forbidden, "The token names no job"))
    }

    fn attempt(&self) -> Attempt {
        Attempt { repo_id: self.repo_id, run_id: self.run_id, attempt: self.attempt }
    }

    fn seal(&self, state: &AppState) -> String {
        let text = serde_json::to_string(self).expect("plain data");
        URL_SAFE_NO_PAD.encode(state.vault.seal(PASS, &text))
    }

    /// Reads a pass that is still good.
    fn open(state: &AppState, pass: &str) -> Option<Self> {
        let text = state.vault.open(PASS, &URL_SAFE_NO_PAD.decode(pass).ok()?)?;
        let job: Self = serde_json::from_str(&text).ok()?;
        job.is_good_at(Utc::now()).then_some(job)
    }

    fn is_good_at(&self, time: DateTime<Utc>) -> bool {
        time < self.until
    }
}

#[derive(Serialize)]
pub struct Pass {
    pass: String,
}

/// A job sends GitHub's token, and gets a pass for `publish`.
pub async fn give_pass(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Pass>> {
    let token = bearer(&headers)?;
    let AppState { signing_keys, github, settings, .. } = &state;
    let claims = oidc::verify(signing_keys, github, settings, Purpose::LiveData, token).await?;
    let job = Job::from_claims(&claims, &settings.organization)?;
    // After the checks, because only jobs of the organization need to know.
    state.live_data.store.check()?;
    Ok(Json(Pass { pass: job.seal(&state) }))
}

/// The values by name. Null removes one.
type Update = BTreeMap<String, Option<Box<RawValue>>>;

fn read_update(body: &[u8]) -> ApiResult<Update> {
    let refuse = |message: String| ApiError::new(ErrorCode::InvalidRequest, message);
    let update: Update = serde_json::from_slice(body)
        .map_err(|error| refuse(format!("The update is not a JSON object: {error}")))?;
    for (name, value) in &update {
        let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
        if name.is_empty() || name.len() > LONGEST_NAME || !name.bytes().all(fits) {
            return Err(refuse(format!(
                "A name has 1 to {LONGEST_NAME} letters, digits, dots, hyphens and underscores"
            )));
        }
        if value.as_ref().is_some_and(|value| value.get().len() > LARGEST_VALUE) {
            let message = format!("The value of {name} has more than {LARGEST_VALUE} bytes");
            return Err(ApiError::new(ErrorCode::TooLarge, message));
        }
    }
    Ok(update)
}

/// A job sends some values with its pass. Each one replaces what the job published under that name.
pub async fn publish(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<StatusCode> {
    let job = Job::open(&state, bearer(&headers)?).ok_or_else(|| {
        ApiError::new(ErrorCode::NotSignedIn, "The pass is not valid, or not any more")
    })?;
    if !state.live_data.allow(job.id) {
        let message = "The job publishes too often";
        return Err(ApiError::new(ErrorCode::RateLimited, message));
    }
    let body = timeout(PATIENCE, to_bytes(body, LARGEST_UPDATE)).await;
    let body = body
        .map_err(|_| ApiError::new(ErrorCode::InvalidRequest, "The update did not arrive in time"))?
        .map_err(|_| {
            let message = format!("The update has more than {LARGEST_UPDATE} bytes");
            ApiError::new(ErrorCode::TooLarge, message)
        })?;
    state.live_data.store.write(job.attempt(), job.id, read_update(&body)?).await?;
    state.live_data.tell(&state.database, &job);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_ends() {
        let until = Utc::now();
        let repo = RepoRef {
            owner: "acme".to_owned().try_into().unwrap(),
            name: "web".to_owned().try_into().unwrap(),
        };
        let job = Job { repo_id: 1, repo, run_id: 2, attempt: 1, id: 3, until };
        assert!(job.is_good_at(until - TimeDelta::seconds(1)));
        assert!(!job.is_good_at(until));
    }

    #[test]
    fn updates_are_checked() {
        let code = |body: &str| read_update(body.as_bytes()).err().map(|error| error.code);
        assert_eq!(code(r#"{ "tests": { "passed": 1 }, "a.b_c-D": null }"#), None);
        assert_eq!(code(&format!(r#"{{ "x": "{}" }}"#, "a".repeat(LARGEST_VALUE - 2))), None);
        for bad in ["", "[]", "1", r#"{"a":}"#, r#"{"":1}"#, r#"{"a b":1}"#, r#"{"a:b":1}"#] {
            assert_eq!(code(bad), Some(ErrorCode::InvalidRequest), "{bad}");
        }
        let long = format!(r#"{{ "{}": 1 }}"#, "a".repeat(LONGEST_NAME + 1));
        assert_eq!(code(&long), Some(ErrorCode::InvalidRequest));
        let large = format!(r#"{{ "x": "{}" }}"#, "a".repeat(LARGEST_VALUE));
        assert_eq!(code(&large), Some(ErrorCode::TooLarge));
    }
}
