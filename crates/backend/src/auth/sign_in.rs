use super::{
    cookies,
    pages::{Problem, organization_settings},
    trips::{self, Trip},
};
use crate::{
    AppState,
    error::ApiError,
    extract::Query,
    github::{Auth, TokenError},
    github_app::{Account, GitHubApp},
    sessions::{self, NewPerson},
};
use axum::{extract::State, http::StatusCode, response::Redirect};
use axum_extra::extract::CookieJar;
use maud::html;
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartQuery {
    /// The page to open after signing in.
    return_to: Option<String>,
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
    url.map_or("/".into(), |url| url[url::Position::BeforePath..].to_owned())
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
) -> Result<(CookieJar, Redirect), Problem> {
    let query = query.0;
    let (jar, trip) = trips::finish(&state, jar, &query.state);
    let Some(Trip::SignIn { verifier, return_to }) = trip else {
        return Err(Problem::lost("/auth/sign-in"));
    };
    let Some(code) = query.code else {
        return Err(refused(query.error.as_deref().unwrap_or("no code")));
    };

    let app = GitHubApp::load(&state).await?.ok_or_else(ApiError::not_signed_in)?;
    let form =
        [("code", &*code), ("code_verifier", &verifier), ("redirect_uri", &callback_url(&state))];
    let tokens = app.exchange(&state, &form).await.map_err(|error| match error {
        TokenError::Refused(code) => refused(&code),
        TokenError::GitHub(error) => ApiError::from(error).into(),
    })?;

    let token = Auth::Bearer(&tokens.access_token);
    let person: NewPerson = state.github.get(token, "/user").await.map_err(ApiError::from)?;
    if !can_see_organization(&state, &app, token).await? {
        app.revoke(&state, &tokens.access_token).await;
        return Err(no_access(&state, &person.login));
    }

    // The session that this browser had before would otherwise stay open without anyone using it.
    sessions::end(&state, &jar).await?;
    let session = sessions::create(&state, &person, &tokens).await?;
    Ok((cookies::set_session(&state, jar, session), Redirect::to(&return_to)))
}

/// GitHub lists the app's installation only to people who can see at least one of its repos.
async fn can_see_organization(
    state: &AppState,
    app: &GitHubApp,
    token: Auth<'_>,
) -> Result<bool, ApiError> {
    #[derive(Deserialize)]
    struct Installation {
        account: Account,
    }
    #[derive(Deserialize)]
    struct Installations {
        installations: Vec<Installation>,
    }
    // The app is private, so it has at most one installation.
    let found: Installations = state.github.get(token, "/user/installations").await?;
    Ok(found.installations.iter().any(|each| each.account.id == app.organization_id))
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

fn no_access(state: &AppState, login: &str) -> Problem {
    let organization = &*state.settings.organization;
    let web = &state.github.urls.web;
    Problem::new(
        StatusCode::FORBIDDEN,
        "You have no access",
        html! {
            p {
                "GitHub says that " strong { (login) } " cannot see any repo of "
                strong { (organization) } " that this app is installed on."
            }
            ul {
                li {
                    "If the organization uses single sign-on, "
                    a href={ (web) "/orgs/" (organization) "/sso" } { "start a session on GitHub" }
                    ", then try again."
                }
                li {
                    "If you should have access, ask an owner of the organization to check your "
                    "teams and "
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
    }
}
