use crate::{AppState, sessions};
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use chrono::TimeDelta;

const SESSION: &str = "custom-ui-session";

/// With the prefix, browsers refuse the cookie from another subdomain. It needs https.
fn full_name(state: &AppState, name: &str) -> String {
    let prefix = if is_https(state) { "__Host-" } else { "" };
    format!("{prefix}{name}")
}

fn is_https(state: &AppState) -> bool {
    state.settings.public_url.scheme() == "https"
}

pub fn get<'a>(state: &AppState, jar: &'a CookieJar, name: &str) -> Option<&'a str> {
    jar.get(&full_name(state, name)).map(Cookie::value)
}

/// `Lax` cookies come along when GitHub sends the browser back, but not with changes that another
/// site makes.
pub fn set(
    state: &AppState,
    jar: CookieJar,
    name: &str,
    value: String,
    lifetime: TimeDelta,
) -> CookieJar {
    let cookie = Cookie::build((full_name(state, name), value))
        .path("/")
        .http_only(true)
        .secure(is_https(state))
        .same_site(SameSite::Lax)
        .max_age(time::Duration::seconds(lifetime.num_seconds()));
    jar.add(cookie)
}

pub fn remove(state: &AppState, jar: CookieJar, name: &str) -> CookieJar {
    set(state, jar, name, String::new(), TimeDelta::zero())
}

pub fn session<'a>(state: &AppState, jar: &'a CookieJar) -> Option<&'a str> {
    get(state, jar, SESSION).filter(|value| !value.is_empty())
}

pub fn set_session(state: &AppState, jar: CookieJar, value: String) -> CookieJar {
    set(state, jar, SESSION, value, sessions::LIFETIME)
}

pub fn remove_session(state: &AppState, jar: CookieJar) -> CookieJar {
    remove(state, jar, SESSION)
}
