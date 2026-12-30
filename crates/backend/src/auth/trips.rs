//! Keeps track of browsers that went to GitHub and have not come back yet.
//!
//! What we need to know when they do is in a cookie, encrypted. Only the browser that left can
//! come back, and any copy of the backend can receive it.

use super::cookies;
use crate::AppState;
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const COOKIE: &str = "custom-ui-trip-";

/// Browsers send every cookie each time, and servers limit how much. People rarely have more tabs
/// than this on their way.
const MOST_AT_ONCE: usize = 5;

#[derive(Serialize, Deserialize)]
pub enum Trip {
    /// To register the app.
    Register,
    SignIn {
        /// Proves to GitHub that the program that asked for a code is the one that uses it.
        verifier: String,
        return_to: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Saved {
    trip: Trip,
    expires_at: DateTime<Utc>,
}

pub fn random_text() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

/// What GitHub gets to see of a verifier.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

/// Gives the `state` that goes along to GitHub and comes back.
pub fn start(state: &AppState, mut jar: CookieJar, trip: Trip) -> (CookieJar, String) {
    let names = jar.iter().map(|cookie| cookie.name().trim_start_matches("__Host-").to_owned());
    let mut old: Vec<_> = names.filter(|name| name.starts_with(COOKIE)).collect();
    // The time in the name puts the oldest first.
    old.sort();
    for name in old.iter().take((old.len() + 1).saturating_sub(MOST_AT_ONCE)) {
        jar = cookies::remove(state, jar, name);
    }

    let id = format!("{:x}-{}", Utc::now().timestamp_millis(), random_text());
    // GitHub's codes last this long too.
    let lifetime = match trip {
        Trip::Register => TimeDelta::hours(1),
        Trip::SignIn { .. } => TimeDelta::minutes(10),
    };
    let saved = Saved { trip, expires_at: Utc::now() + lifetime };
    let saved = serde_json::to_string(&saved).expect("plain data");
    let value = URL_SAFE_NO_PAD.encode(state.vault.seal(&place(&id), &saved));
    (cookies::set(state, jar, &format!("{COOKIE}{id}"), value, lifetime), id)
}

/// Gives the trip that a browser comes back from, if this is the browser that left.
pub fn finish(state: &AppState, jar: CookieJar, id: &str) -> (CookieJar, Option<Trip>) {
    let name = format!("{COOKIE}{id}");
    let Some(value) = cookies::get(state, &jar, &name) else { return (jar, None) };
    let saved = URL_SAFE_NO_PAD
        .decode(value)
        .ok()
        .and_then(|sealed| state.vault.open(&place(id), &sealed))
        .and_then(|saved| serde_json::from_str::<Saved>(&saved).ok())
        .filter(|saved| saved.expires_at > Utc::now());
    (cookies::remove(state, jar, &name), saved.map(|saved| saved.trip))
}

fn place(id: &str) -> String {
    format!("trip {id}")
}
