use super::{
    cookies,
    pages::{Problem, layout, organization_settings},
    trips::{self, Trip},
};
use crate::{
    AppState,
    access::{self, Access},
    error::ApiError,
    extract::Query,
    github::{Auth, TokenError, Tokens},
    github_app::GitHubApp,
    sessions::{self, Account, SignedIn},
};
use axum::{
    extract::State,
    http::{StatusCode, Uri},
    response::{Html, Redirect},
};
use axum_extra::extract::CookieJar;
use maud::html;
use serde::Deserialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartQuery {
    /// The page to open after signing in.
    return_to: Option<String>,
}

fn with_return_to(address: &str, page: &str) -> String {
    let query =
        url::form_urlencoded::Serializer::new(String::new()).append_pair("returnTo", page).finish();
    format!("{address}?{query}")
}

/// The address of the page for people who are not signed in, and who wanted to open `wanted`.
pub fn signed_out_page(wanted: &Uri) -> String {
    with_return_to("/auth/signed-out", wanted.path_and_query().map_or("/", |page| page.as_str()))
}

/// The only page that people see without signing in. It tells nothing about the frontend.
pub async fn signed_out(
    State(state): State<AppState>,
    jar: CookieJar,
    query: Query<StartQuery>,
) -> Result<Result<Redirect, Html<String>>, Problem> {
    let return_to = local_page(&state.settings.public_url, query.0.return_to.as_deref());
    if SignedIn::find(&state, &jar).await?.is_some() {
        return Ok(Ok(Redirect::to(&return_to)));
    }
    let sign_in = with_return_to("/auth/sign-in", &return_to);
    let content = html! {
        p { "You are not signed in." }
        p { a.button href=(sign_in) { "Sign in with GitHub" } }
    };
    Ok(Err(layout("Sign in", content)))
}

/// Sends the browser to GitHub.
pub async fn start(
    State(state): State<AppState>,
    jar: CookieJar,
    query: Query<StartQuery>,
) -> Result<(CookieJar, Redirect), Problem> {
    let app = GitHubApp::load(&state).await?.filter(|app| app.installed);
    let Some(app) = app else { return Ok((jar, Redirect::to("/auth/setup"))) };

    let verifier = trips::random_text();
    let challenge = trips::challenge(&verifier);
    let return_to = local_page(&state.settings.public_url, query.0.return_to.as_deref());
    let (jar, id) = trips::start(&state, jar, Trip::SignIn { verifier, return_to });
    let query = [
        ("client_id", &*app.client_id),
        ("redirect_uri", &callback_url(&state)),
        ("state", &id),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ];
    let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish();
    let url = format!("{}/login/oauth/authorize?{query}", state.github.urls.web);
    Ok((jar, Redirect::to(&url)))
}

fn callback_url(state: &AppState) -> String {
    state.settings.public_url.join("/auth/callback").expect("a plain path").into()
}

/// Browsers and servers refuse long cookies, and this goes into one.
const LONGEST_PAGE: usize = 1000;

/// Gives the path and query to return to. Anything that leads elsewhere becomes the first page.
fn local_page(public_url: &Url, wanted: Option<&str>) -> String {
    let url = wanted
        .filter(|wanted| wanted.starts_with('/'))
        .and_then(|wanted| public_url.join(wanted).ok())
        .filter(|url| url.origin() == public_url.origin())
        // Two slashes at the start would lead to another host after all.
        .filter(|url| !url.path().starts_with("//"))
        // Signing in must not lead back to signing in.
        .filter(|url| !url.path().starts_with("/auth/"));
    url.map(|url| url[url::Position::BeforePath..].to_owned())
        .filter(|page| page.len() <= LONGEST_PAGE)
        .unwrap_or("/".into())
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    #[serde(default)]
    state: String,
    error: Option<String>,
}

/// Receives the browser back from GitHub, and starts a session.
pub async fn callback(
    State(state): State<AppState>,
    jar: CookieJar,
    query: Query<CallbackQuery>,
) -> (CookieJar, Result<Redirect, Problem>) {
    let (jar, trip) = trips::finish(&state, jar, &query.0.state);
    // In its own task, so that a new token is not forgotten halfway when the browser goes away.
    let (browser, result) = oneshot::channel();
    let work = finish(state.clone(), jar.clone(), query.0, trip);
    let task_state = state.clone();
    tokio::spawn(async move {
        if let Err(Ok((session, _))) = browser.send(work.await) {
            // Nobody got the cookie of this session.
            if let Err(error) = sessions::end_by_cookie(&task_state, &session).await {
                tracing::warn!(%error, "could not end a session that nobody can use");
            }
        }
    });
    match result.await.unwrap_or_else(|panic| Err(ApiError::internal(panic).into())) {
        Ok((session, redirect)) => (cookies::set_session(&state, jar, session), Ok(redirect)),
        Err(problem) => (jar, Err(problem)),
    }
}

/// Gives the text for the session's cookie, and where to go.
async fn finish(
    state: AppState,
    jar: CookieJar,
    query: CallbackQuery,
    trip: Option<Trip>,
) -> Result<(String, Redirect), Problem> {
    let Some(Trip::SignIn { verifier, return_to }) = trip else {
        return Err(Problem::lost("/auth/sign-in"));
    };
    let Some(code) = query.code else {
        return Err(refused(query.error.as_deref().unwrap_or("no code")));
    };

    let app = GitHubApp::load(&state).await?.ok_or_else(ApiError::not_signed_in)?;
    let form =
        [("code", &*code), ("code_verifier", &verifier), ("redirect_uri", &callback_url(&state))];
    state.sign_ins.count()?;
    let tokens = app.exchange(&state, &form).await.map_err(|error| match error {
        TokenError::Refused(code) => refused(&code),
        TokenError::GitHub(error) => ApiError::from(error).into(),
    })?;

    let token = tokens.access_token.clone();
    let session = start_session(&state, &jar, &app, tokens).await;
    if session.is_err() {
        app.revoke(&state, &token).await;
    }
    Ok((session?, Redirect::to(&return_to)))
}

async fn start_session(
    state: &AppState,
    jar: &CookieJar,
    app: &GitHubApp,
    tokens: Tokens,
) -> Result<String, Problem> {
    let person: Account = state
        .github
        .get(Auth::Bearer(&tokens.access_token), "/user")
        .await
        .map_err(ApiError::from)?;
    // Nothing about the person is saved before this.
    let access = access::check(state, app, &tokens.access_token).await.map_err(ApiError::from)?;
    if access != Access::Allowed {
        return Err(no_access(state, &person.login, access));
    }

    // The session that this browser had before would otherwise stay open without anyone using it.
    sessions::end(state, jar).await?;
    Ok(sessions::create(state, app, person, tokens).await?)
}

/// GitHub allows an app 2,000 token requests an hour. Anyone can cause one here, with a code that they
/// made up. This keeps the rest for refreshing the tokens of people who are signed in, which matters
/// more: a flood of made-up codes stops new sign-ins for the hour instead. A proxy in front of the
/// backend can prevent that with a limit for each visitor.
#[derive(Clone, Default)]
pub struct SignInLimit(Arc<Mutex<Option<(Instant, u32)>>>);

impl SignInLimit {
    /// For each copy of the backend, so this fits up to three.
    const PER_HOUR: u32 = 600;

    fn count(&self) -> Result<(), Problem> {
        let mut window = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (since, count) = window
            .take()
            .filter(|(since, _)| since.elapsed() < Duration::from_secs(3600))
            .unwrap_or_else(|| (Instant::now(), 0));
        *window = Some((since, count + 1));
        if count < Self::PER_HOUR {
            return Ok(());
        }
        tracing::warn!("too many sign-ins in this hour");
        Err(Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins",
            html! { p { "Too many people are signing in right now. Try again in an hour." } },
        ))
    }
}

fn refused(code: &str) -> Problem {
    tracing::info!(code, "GitHub refused a sign-in");
    Problem::new(
        StatusCode::FORBIDDEN,
        "GitHub did not sign you in",
        html! {
            @if code == "access_denied" {
                p { "You can sign in here after you authorize the app on GitHub." }
            } @else {
                p { "GitHub gave this reason: " code { (code) } "." }
            }
            p { a.button href="/auth/sign-in" { "Try again" } }
        },
    )
}

fn no_access(state: &AppState, login: &str, access: Access) -> Problem {
    let organization = &*state.settings.organization;
    let web = &state.github.urls.web;
    let team = state.settings.team.as_deref().filter(|_| access == Access::NotInTeam);
    tracing::info!(?access, "refused a sign-in");
    Problem::new(
        StatusCode::FORBIDDEN,
        "You have no access",
        html! {
            p {
                "Only members of "
                @if let Some(team) = team { "the team " strong { (team) } " in " }
                strong { (organization) } " can sign in here. On GitHub you are "
                strong { (login) } "."
            }
            ul {
                li { "Were you invited? Then accept the invitation on GitHub first." }
                li {
                    "Does the organization use single sign-on? Then "
                    a href={ (web) "/orgs/" (organization) "/sso" } { "start a session on GitHub" }
                    " first."
                }
                li {
                    "Otherwise, ask an owner of the organization. They can also check "
                    a href=(organization_settings(state, "installations")) { "the installed apps" }
                    "."
                }
            }
            p { a.button href="/auth/sign-in" { "Try again" } }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_up_codes_cannot_use_up_githubs_limit() {
        let limit = SignInLimit::default();
        for _ in 0..SignInLimit::PER_HOUR {
            assert!(limit.count().is_ok());
        }
        assert!(limit.count().is_err());
        *limit.0.lock().unwrap() = Instant::now()
            .checked_sub(Duration::from_secs(3601))
            .map(|since| (since, SignInLimit::PER_HOUR));
        assert!(limit.count().is_ok());
    }

    #[test]
    fn signing_in_returns_only_to_pages_of_this_app() {
        let public_url = Url::parse("https://ci.example.com").unwrap();
        let page = |wanted: &str| local_page(&public_url, Some(wanted));
        assert_eq!(page("/runs/3?tab=log&x=%2F"), "/runs/3?tab=log&x=%2F");
        assert_eq!(page("/a b"), "/a%20b");
        assert_eq!(local_page(&public_url, None), "/");
        for bad in [
            "",
            "runs",
            "https://evil.example/x",
            "//evil.example/x",
            "/\\evil.example",
            "/\t/evil.example",
            "/.//evil.example",
            "/x/..//evil.example",
            "javascript:alert(1)",
            "/auth/sign-in",
            "/x/../auth/callback?code=1",
        ] {
            assert_eq!(page(bad), "/", "{bad}");
        }
        assert_eq!(page(&format!("/{}", "a".repeat(1000))), "/");
    }
}
