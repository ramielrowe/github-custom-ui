//! Registers the app, signs in and calls GitHub like a browser and later handlers do, against the
//! simulated GitHub and a real database.

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header::HeaderMap},
    routing::{any, get, post},
};
use axum_extra::extract::CookieJar;
use backend::{
    AppState, app,
    config::Settings,
    error::ErrorCode,
    frontend::Frontend,
    github::GitHubUrls,
    github_app::{GitHubApp, Registration},
    sessions::SignedIn,
};
use chrono::TimeDelta;
use futures_util::future::join_all;
use github_simulator::{App, AppInput, Membership, RepoInput, Role, Simulator};
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore};
use tower::ServiceExt;
use url::Url;

const PUBLIC_URL: &str = "https://ci.example.com";

/// One private repo. Alice can write to it. Eve can too, but is not in the organization.
async fn github() -> Simulator {
    let github = Simulator::start("acme").await;
    github.add_user("alice");
    github.add_user("bob");
    github.add_user("eve");
    github.set_membership("eve", Membership::None);
    let access = [("alice", Role::Write), ("bob", Role::Read), ("eve", Role::Write)];
    github.add_repo("web", RepoInput { private: true, access: &access, files: &[] });
    github
}

fn settings(github: &Simulator) -> Settings {
    let url = Url::parse(&github.urls().web).unwrap();
    Settings {
        public_url: PUBLIC_URL.parse().unwrap(),
        webhook_url: Some("https://hooks.example.com/github".parse().unwrap()),
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github: GitHubUrls::simulated(&url, &url),
        frontend: None,
        disabled_actions: Vec::new(),
    }
}

/// Stands between the backend and GitHub's address for tokens, to cause trouble there.
#[derive(Clone)]
struct TokenGate {
    url: Url,
    calls: Arc<AtomicUsize>,
    failing: Arc<AtomicBool>,
    /// GitHub's answer to each call needs a permit to get back.
    open: Arc<Semaphore>,
}

impl TokenGate {
    async fn start(github: &Simulator) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gate = Self {
            url: format!("http://{}", listener.local_addr().unwrap()).parse().unwrap(),
            calls: Arc::default(),
            failing: Arc::default(),
            open: Arc::new(Semaphore::new(1000)),
        };
        let target = format!("{}/login/oauth/access_token", github.urls().web);
        let this = gate.clone();
        let forward = async move |body: String| {
            if this.failing.load(Ordering::Relaxed) {
                this.calls.fetch_add(1, Ordering::Relaxed);
                return (StatusCode::SERVICE_UNAVAILABLE, String::new());
            }
            let request = github_client().post(target).header("accept", "application/json");
            let request = request.header("content-type", "application/x-www-form-urlencoded");
            let answer = request.body(body).send().await.unwrap().text().await.unwrap();
            this.calls.fetch_add(1, Ordering::Relaxed);
            let _permit = this.open.acquire().await.unwrap();
            (StatusCode::OK, answer)
        };
        let router = Router::new().route("/login/oauth/access_token", post(forward));
        tokio::spawn(async move { axum::serve(listener, router).await });
        gate
    }

    /// Another copy of the backend, which gets its tokens through here.
    fn backend(&self, github: &Simulator, database: &PgPool) -> AppState {
        let mut settings = settings(github);
        settings.github.web_internal = self.url.as_str().trim_end_matches('/').to_owned();
        AppState::new(database.clone(), settings)
    }

    fn calls(&self) -> usize {
        self.calls.swap(0, Ordering::Relaxed)
    }

    async fn wait_for_call(&self) {
        while self.calls.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

/// Stands between the backend and GitHub's API, to cause trouble there.
#[derive(Clone)]
struct ApiGate {
    url: String,
    trouble: Arc<Mutex<Option<Trouble>>>,
    calls: Arc<AtomicUsize>,
}

/// The path that has trouble, and the answer to it. Without an answer, it stays silent.
type Trouble = (&'static str, Option<Answer>);
type Answer = (u16, &'static str);

const MEMBERSHIP: &str = "/user/memberships/orgs/acme";

impl ApiGate {
    async fn start(github: &Simulator) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gate = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            trouble: Arc::default(),
            calls: Arc::default(),
        };
        let (this, api) = (gate.clone(), github.urls().api);
        let forward = async move |request: Request<Body>| {
            let (mut parts, body) = request.into_parts();
            let trouble = *this.trouble.lock().unwrap();
            if let Some((_, answer)) = trouble.filter(|(path, _)| *path == parts.uri.path()) {
                this.calls.fetch_add(1, Ordering::Relaxed);
                let Some((status, text)) = answer else { return std::future::pending().await };
                return (StatusCode::from_u16(status).unwrap(), text.to_owned());
            }
            parts.headers.remove("host");
            let body = to_bytes(body, usize::MAX).await.unwrap();
            let request = github_client().request(parts.method, format!("{api}{}", parts.uri));
            let answer = request.headers(parts.headers).body(body).send().await.unwrap();
            (answer.status(), answer.text().await.unwrap())
        };
        let router = Router::new().fallback(forward);
        tokio::spawn(async move { axum::serve(listener, router).await });
        gate
    }

    fn cause(&self, path: &'static str, answer: Option<Answer>) {
        *self.trouble.lock().unwrap() = Some((path, answer));
        self.calls.store(0, Ordering::Relaxed);
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    fn backend(&self, github: &Simulator, database: &PgPool) -> AppState {
        let mut settings = settings(github);
        settings.github.api = self.url.clone();
        AppState::new(database.clone(), settings)
    }
}

/// Registers and installs the app without the pages.
async fn registered(github: &Simulator, database: &PgPool) -> (AppState, App) {
    let state = AppState::new(database.clone(), settings(github));
    let callback = format!("{PUBLIC_URL}/auth/callback");
    let app = github.add_app(AppInput::for_tests(&callback, "http://127.0.0.1:1/"));
    let registration = json!({
        "id": app.id, "slug": app.slug, "client_id": app.client_id,
        "client_secret": app.client_secret, "pem": app.private_key_pem(),
        "webhook_secret": app.webhook.secret, "owner": { "id": 1, "login": "acme" },
    });
    let registration: Registration = serde_json::from_value(registration).unwrap();
    assert!(GitHubApp::save(&state, &registration).await.unwrap());
    github.install(app.id, "alice", None);
    let mut saved = GitHubApp::load(&state).await.unwrap().unwrap();
    assert!(saved.check_installed(&state).await.unwrap());
    (state, app)
}

/// Follows links by hand and keeps cookies.
struct Browser {
    app: Router,
    cookies: BTreeMap<String, String>,
}

struct Page {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Page {
    fn location(&self) -> &str {
        assert_eq!(self.status, StatusCode::SEE_OTHER, "{}", self.text);
        self.headers["location"].to_str().unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }
}

impl Browser {
    fn new(state: &AppState) -> Self {
        Self { app: app(state.clone()), cookies: BTreeMap::new() }
    }

    fn cookie_header(&self) -> String {
        let pairs = self.cookies.iter().map(|(name, value)| format!("{name}={value}"));
        pairs.collect::<Vec<_>>().join("; ")
    }

    async fn send(&mut self, method: &str, address: &str) -> Page {
        let path = address.strip_prefix(PUBLIC_URL).unwrap_or(address);
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("cookie", self.cookie_header())
            .header("x-custom-ui", "1")
            .body(Body::empty());
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        for cookie in response.headers().get_all("set-cookie") {
            let cookie = cookie.to_str().unwrap();
            for part in ["; HttpOnly", "; Secure", "; SameSite=Lax", "; Path=/"] {
                assert!(cookie.contains(part), "{cookie}");
            }
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            assert!(name.starts_with("__Host-"), "{name}");
            if cookie.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        for kind in ["ghu_", "ghr_", "BEGIN RSA"] {
            assert!(!format!("{:?}{text}", parts.headers).contains(kind), "a browser got a secret");
        }
        Page { status: parts.status, headers: parts.headers, text }
    }

    async fn get(&mut self, address: &str) -> Page {
        self.send("GET", address).await
    }

    async fn session(&mut self) -> Value {
        let page = self.get("/api/v1/session").await;
        assert_eq!(page.status, StatusCode::OK);
        page.json()
    }

    /// Goes through GitHub and back, and gives the page after that.
    async fn sign_in(&mut self, login: &str, start: &str) -> Page {
        let to_github = self.get(start).await.location().to_owned();
        let back = on_github(&format!("{to_github}&simulated_user={login}")).await;
        self.get(&back).await
    }
}

/// Opens a page of GitHub and gives the address that it leads to.
async fn on_github(url: &str) -> String {
    let response = github_client().get(url).send().await.unwrap();
    response.headers()["location"].to_str().unwrap().to_owned()
}

fn github_client() -> Client {
    Client::builder().user_agent("tests").no_proxy().redirect(Policy::none()).build().unwrap()
}

/// The text between two others.
fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    text.split_once(start).unwrap().1.split_once(end).unwrap().0
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

async fn signed_in(state: &AppState, browser: &Browser) -> SignedIn {
    let headers = HeaderMap::from_iter(
        [("cookie".parse().unwrap(), browser.cookie_header())]
            .map(|(name, value): (axum::http::HeaderName, String)| (name, value.parse().unwrap())),
    );
    SignedIn::find(state, &CookieJar::from_headers(&headers)).await.unwrap().unwrap()
}

/// Makes the backend think that the access tokens are about to expire.
async fn expire_tokens(database: &PgPool) {
    let query = "update sessions set access_expires_at = now() + interval '1 minute'";
    sqlx::query(query).execute(database).await.unwrap();
}

async fn session_count(database: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from sessions").fetch_one(database).await.unwrap()
}

async fn login(person: &SignedIn) -> Result<String, ErrorCode> {
    let user: Result<Value, _> = person.get("/user").await;
    user.map(|user| user["login"].as_str().unwrap().to_owned()).map_err(|error| error.code)
}

/// Sends the registration form to GitHub, and gives the address that GitHub sends the browser to.
async fn register_on_github(page: &Page) -> (Value, String) {
    let action = unescape(between(&page.text, "action=\"", "\""));
    let manifest = unescape(between(&page.text, "name=\"manifest\" value=\"", "\""));
    let form = [("manifest", &manifest)];
    let response = github_client().post(action).form(&form).send().await.unwrap();
    let back = response.headers()["location"].to_str().unwrap().to_owned();
    (serde_json::from_str(&manifest).unwrap(), back)
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn from_nothing_to_signed_in(database: PgPool) {
    let github = github().await;
    let state = AppState::new(database.clone(), settings(&github));
    let mut browser = Browser::new(&state);

    // Signing in leads to the setup while there is no app.
    assert_eq!(browser.get("/auth/sign-in").await.location(), "/auth/setup");
    for guess in ["/auth/setup", "/auth/setup?setupCode=guess"] {
        let page = browser.get(guess).await;
        assert_eq!(page.status, StatusCode::FORBIDDEN);
        assert!(!page.text.contains("manifest"));
    }
    let page = browser.get(&state.setup_link()).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers["cache-control"], "no-store");
    assert_eq!(page.headers["referrer-policy"], "no-referrer");
    let policy = page.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'"));
    assert!(policy.contains(&format!("form-action 'self' {};", github.urls().web)));

    let (manifest, back) = register_on_github(&page).await;
    assert_eq!(manifest["public"], false);
    assert_eq!(
        manifest["hook_attributes"],
        json!({ "url": "https://hooks.example.com/github", "active": true })
    );
    assert_eq!(
        manifest["default_permissions"],
        json!({ "actions": "write", "contents": "read", "deployments": "read", "members": "read",
            "metadata": "read" })
    );

    // Another browser cannot finish it, and a second tab does not get in the way.
    let stranger = Browser::new(&state).get(&back).await;
    assert_eq!(stranger.status, StatusCode::BAD_REQUEST);
    browser.get(&state.setup_link()).await;
    assert_eq!(browser.get(&back).await.location(), "/auth/setup");
    assert_eq!(browser.get(&back).await.status, StatusCode::BAD_REQUEST);

    assert_eq!(browser.get("/auth/sign-in").await.location(), "/auth/setup");
    let page = browser.get("/auth/setup").await;
    let install = between(&page.text, "class=\"button\" href=\"", "\"").to_owned();
    assert!(on_github(&install).await.starts_with(&format!("{PUBLIC_URL}/auth/setup?")));
    let page = browser.get("/auth/setup?installation_id=1&setup_action=install").await;
    assert!(page.text.contains("Sign in with GitHub"), "{}", page.text);

    assert_eq!(browser.session().await, json!({ "status": "signed_out" }));
    let page = browser.sign_in("alice", "/auth/sign-in?returnTo=%2Fruns%3Fa%3D1").await;
    assert_eq!(page.location(), "/runs?a=1");
    let session = browser.session().await;
    assert_eq!(session["status"], "signed_in");
    assert_eq!(session["person"]["login"], "alice");
    assert_eq!(session["organization"], "acme");

    // Nothing in the database gives access without the key.
    let app = GitHubApp::load(&state).await.unwrap().unwrap();
    for table in ["github_app", "sessions"] {
        let query = sqlx::AssertSqlSafe(format!("select {table}::text from {table}"));
        let row: String = sqlx::query_scalar(query).fetch_one(&database).await.unwrap();
        let readable = |text: &str| {
            let hex: String = text.bytes().map(|byte| format!("{byte:02x}")).collect();
            row.contains(text) || row.contains(&hex)
        };
        for cookie in browser.cookies.values() {
            assert!(!readable(cookie));
        }
        for secret in ["ghu_", "ghr_", "BEGIN", &app.client_secret] {
            assert!(!readable(secret), "{table} shows {secret}");
        }
    }
    let other_key = Settings { encryption_key: [2; 32], ..settings(&github) };
    let error = GitHubApp::load(&AppState::new(database, other_key)).await.err().unwrap();
    assert!(error.to_string().contains("ENCRYPTION_KEY"));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn an_app_of_another_organization_is_refused(database: PgPool) {
    let github = github().await;
    let state = AppState::new(database.clone(), settings(&github));
    let other =
        Settings { organization: "other".to_owned().try_into().unwrap(), ..settings(&github) };
    let page = Browser::new(&state).get(&state.setup_link()).await;
    let (_, back) = register_on_github(&page).await;
    let code = between(&back, "code=", "&");

    let other = AppState::new(database, other);
    let mut elsewhere = Browser::new(&other);
    let page = elsewhere.get(&other.setup_link()).await;
    let id = between(&page.text, "?state=", "\"");
    let page = elsewhere.get(&format!("/auth/setup/created?code={code}&state={id}")).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert!(GitHubApp::load(&state).await.unwrap().is_none());
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn two_owners_at_once_end_up_with_one_app(database: PgPool) {
    let github = github().await;
    let state = AppState::new(database, settings(&github));
    let (mut first, mut second) = (Browser::new(&state), Browser::new(&state));
    let (_, first_back) = register_on_github(&first.get(&state.setup_link()).await).await;
    let (_, second_back) = register_on_github(&second.get(&state.setup_link()).await).await;
    assert_eq!(first.get(&first_back).await.location(), "/auth/setup");
    let kept = GitHubApp::load(&state).await.unwrap().unwrap().id;
    let page = second.get(&second_back).await;
    assert_eq!(page.status, StatusCode::CONFLICT);
    assert!(page.text.contains("/organizations/acme/settings/apps"));
    assert_eq!(GitHubApp::load(&state).await.unwrap().unwrap().id, kept);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_deleted_app_is_reported_and_can_be_forgotten(database: PgPool) {
    let github = github().await;
    let _ = registered(&github, &database).await;
    sqlx::query("update github_app set installed = false").execute(&database).await.unwrap();
    // A GitHub that does not know the app.
    let state = AppState::new(database.clone(), settings(&self::github().await));
    let page = Browser::new(&state).get("/auth/setup").await;
    assert_eq!(page.status, StatusCode::BAD_GATEWAY);
    assert!(page.text.contains("forget-app"));

    assert_eq!(GitHubApp::forget(&state.database).await.unwrap().as_deref(), Some("custom-ui"));
    assert_eq!(GitHubApp::forget(&state.database).await.unwrap(), None);
    let page = Browser::new(&state).get(&state.setup_link()).await;
    assert!(page.text.contains("Register the app on GitHub"));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn sign_in_finishes_only_in_the_browser_that_started_it(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    let mut attacker = Browser::new(&state);
    let to_github = attacker.get("/auth/sign-in").await.location().to_owned();
    let back = on_github(&format!("{to_github}&simulated_user=bob")).await;

    // The attacker's link, in someone else's browser: without a trip, and in the middle of one.
    assert_eq!(browser.get(&back).await.status, StatusCode::BAD_REQUEST);
    let own = browser.get("/auth/sign-in").await.location().to_owned();
    assert_eq!(browser.get(&back).await.status, StatusCode::BAD_REQUEST);
    let id = between(&own, "state=", "&");
    let code = between(&back, "code=", "&");
    // GitHub refuses the code, because it belongs to another verifier.
    let page = browser.get(&format!("/auth/callback?code={code}&state={id}")).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert_eq!(browser.session().await["status"], "signed_out");
    assert_eq!(session_count(&database).await, 0);

    let denied = attacker.get("/auth/sign-in").await.location().to_owned();
    let id = between(&denied, "state=", "&");
    let page = attacker.get(&format!("/auth/callback?error=access_denied&state={id}")).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let page = attacker.get("/auth/callback?error=%3Cscript%3E&state=x").await;
    assert!(!page.text.contains("<script"));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn many_tabs_do_not_pile_up_cookies(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    for _ in 0..12 {
        browser.get("/auth/sign-in").await;
        assert!(browser.cookies.len() <= 5);
    }
    // The latest ones still work.
    let to_github = browser.get("/auth/sign-in").await.location().to_owned();
    browser.get("/auth/sign-in").await;
    let back = on_github(&format!("{to_github}&simulated_user=alice")).await;
    assert_eq!(browser.get(&back).await.location(), "/");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_refused_sign_in_leaves_nothing_behind(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    github.set_team("deployers", &["alice"]);
    github.invite_to_team("deployers", "bob");
    let team =
        Settings { team: Some("deployers".to_owned().try_into().unwrap()), ..settings(&github) };
    let with_team = AppState::new(database.clone(), team);

    let before = everything_in(&database).await;
    for (state, login, membership, reason) in [
        (&state, "eve", Membership::None, "Only members of <strong>acme"),
        (&state, "eve", Membership::Invited, "Only members of <strong>acme"),
        (&with_team, "eve", Membership::Active, "the team <strong>deployers"),
        // Bob has not accepted the invitation to the team.
        (&with_team, "bob", Membership::Active, "the team <strong>deployers"),
        (&with_team, "eve", Membership::None, "Only members of <strong>acme"),
    ] {
        github.set_membership(login, membership);
        let mut browser = Browser::new(state);
        let page = browser.sign_in(login, "/auth/sign-in").await;
        assert_eq!(page.status, StatusCode::FORBIDDEN, "{login} {membership:?}");
        assert!(page.text.contains(reason), "{login} {membership:?}: {}", page.text);
        assert!(browser.cookies.is_empty());
        assert_eq!(everything_in(&database).await, before, "{login} {membership:?}");
        assert_eq!(github.sign_in_count(), 0, "GitHub still knows a token");
    }

    let mut browser = Browser::new(&with_team);
    assert_eq!(browser.sign_in("alice", "/auth/sign-in").await.location(), "/");
    assert_ne!(everything_in(&database).await, before);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn nobody_gets_in_without_a_clear_answer(database: PgPool) {
    let github = github().await;
    registered(&github, &database).await;
    let gate = ApiGate::start(&github).await;
    let state = gate.backend(&github, &database);
    let before = everything_in(&database).await;
    for (path, trouble, status) in [
        ("/user", (503, ""), 502),
        (MEMBERSHIP, (503, ""), 502),
        (MEMBERSHIP, (429, "{}"), 429),
        (MEMBERSHIP, (200, "{}"), 500),
        // An organization can block an app, or ask for single sign-on first.
        (MEMBERSHIP, (403, r#"{ "message": "Resource protected by organization SAML" }"#), 403),
    ] {
        gate.cause(path, Some(trouble));
        let mut browser = Browser::new(&state);
        let page = browser.sign_in("alice", "/auth/sign-in").await;
        assert_eq!(page.status, status, "{path} {trouble:?}: {}", page.text);
        assert_eq!(page.text.contains("Only members of"), status == 403);
        assert_eq!(gate.calls(), 1);
        assert!(browser.cookies.is_empty());
        assert_eq!(everything_in(&database).await, before, "{path} {trouble:?}");
        assert_eq!(github.sign_in_count(), 0, "{path} {trouble:?}");
    }

    // The browser goes away, and GitHub never answers.
    gate.cause(MEMBERSHIP, None);
    let called = async {
        while gate.calls() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    leave_during_sign_in(&state, called).await;
    wait_until_signed_out(&github).await;
    assert_eq!(everything_in(&database).await, before);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_session_that_no_browser_got_is_ended(database: PgPool) {
    let github = github().await;
    registered(&github, &database).await;
    let gate = TokenGate::start(&github).await;
    gate.open.forget_permits(1000);
    leave_during_sign_in(&gate.backend(&github, &database), gate.wait_for_call()).await;
    gate.open.add_permits(1000);
    wait_until_signed_out(&github).await;
    assert_eq!(session_count(&database).await, 0);
}

/// Closes the browser in the middle of a sign-in that alice has access for.
async fn leave_during_sign_in(state: &AppState, moment: impl Future<Output = ()>) {
    let mut browser = Browser::new(state);
    let sign_in = tokio::spawn(async move { browser.sign_in("alice", "/auth/sign-in").await });
    moment.await;
    sign_in.abort();
    assert!(sign_in.await.is_err());
}

async fn wait_until_signed_out(github: &Simulator) {
    assert_eq!(github.sign_in_count(), 1);
    let signed_out = async {
        while github.sign_in_count() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), signed_out).await.unwrap();
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn another_organization_with_the_same_name_does_not_count(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let query = "update github_app set organization_id = organization_id + 1";
    sqlx::query(query).execute(&database).await.unwrap();
    let page = Browser::new(&state).sign_in("alice", "/auth/sign-in").await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert_eq!((session_count(&database).await, github.sign_in_count()), (0, 0));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_session_that_cannot_be_saved_leaves_no_token(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    sqlx::query("alter table sessions rename to gone").execute(&database).await.unwrap();
    let page = Browser::new(&state).sign_in("alice", "/auth/sign-in").await;
    assert_eq!(page.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(github.sign_in_count(), 0);
}

/// Every row of every table, with the transaction that wrote it. Also how many rows were ever added,
/// so that one that is deleted again shows too.
async fn everything_in(database: &PgPool) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.tables where table_schema = 'public'
         order by 1",
    )
    .fetch_all(database)
    .await
    .unwrap();
    assert!(tables.len() >= 3);
    let mut found = Vec::new();
    for table in tables {
        let query =
            format!("select '{table} ' || xmin || ' ' || t::text from {table} t order by 1");
        let rows: Vec<String> =
            sqlx::query_scalar(sqlx::AssertSqlSafe(query)).fetch_all(database).await.unwrap();
        found.extend(rows);
        let query = format!("select '{table} ' || pg_relation_size('{table}')");
        found.push(
            sqlx::query_scalar(sqlx::AssertSqlSafe(query)).fetch_one(database).await.unwrap(),
        );
    }
    found
}

/// Makes the last check of everyone's access older.
async fn age_checks(database: &PgPool, age: &str) {
    let query =
        format!("update sessions set checked_at = now() - interval '{age}', next_check_at = now()");
    sqlx::query(sqlx::AssertSqlSafe(query)).execute(database).await.unwrap();
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn people_who_lose_access_are_signed_out(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    github.set_team("deployers", &["alice", "bob"]);
    let team =
        Settings { team: Some("deployers".to_owned().try_into().unwrap()), ..settings(&github) };
    let with_team = AppState::new(database.clone(), team);

    for leave_team in [false, true] {
        let state = if leave_team { &with_team } else { &state };
        let mut browser = Browser::new(state);
        browser.sign_in("bob", "/auth/sign-in").await;
        // A check that goes well counts for ten more minutes.
        age_checks(&database, "11 minutes").await;
        assert_eq!(browser.session().await["status"], "signed_in");
        if leave_team {
            github.set_team("deployers", &["alice"]);
        } else {
            github.set_membership("bob", Membership::None);
        }
        assert_eq!(browser.session().await["status"], "signed_in");
        age_checks(&database, "11 minutes").await;
        assert_eq!(browser.session().await["status"], "signed_out");
        assert_eq!(session_count(&database).await, 0);
        assert_eq!(github.sign_in_count(), 0);
        github.set_membership("bob", Membership::Active);
        github.set_team("deployers", &["alice", "bob"]);
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_check_without_an_answer_signs_nobody_out(database: PgPool) {
    let github = github().await;
    registered(&github, &database).await;
    let gate = ApiGate::start(&github).await;
    let mut browser = Browser::new(&gate.backend(&github, &database));
    browser.sign_in("alice", "/auth/sign-in").await;
    for trouble in [Some((503, "")), Some((429, "{}")), None] {
        gate.cause(MEMBERSHIP, trouble);
        age_checks(&database, "11 minutes").await;
        // GitHub gets a pause after an error, and one question at a time while it is slow.
        for _ in 0..3 {
            assert_eq!(browser.session().await["status"], "signed_in", "{trouble:?}");
        }
        assert_eq!(gate.calls(), 1, "{trouble:?}");
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_no_counts_even_if_the_session_cannot_be_deleted(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("bob", "/auth/sign-in").await;
    github.set_membership("bob", Membership::None);
    age_checks(&database, "11 minutes").await;
    let query = "create rule keep as on delete to sessions do instead select 1 / 0";
    sqlx::query(query).execute(&database).await.unwrap();
    assert_eq!(browser.session().await["status"], "signed_out");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn access_is_trusted_for_an_hour_without_github(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let nowhere = Url::parse("http://127.0.0.1:1").unwrap();
    let cut_off =
        Settings { github: GitHubUrls::simulated(&nowhere, &nowhere), ..settings(&github) };
    let mut elsewhere = Browser::new(&AppState::new(database.clone(), cut_off));
    elsewhere.cookies = browser.cookies.clone();

    age_checks(&database, "50 minutes").await;
    assert_eq!(elsewhere.session().await["status"], "signed_in");
    age_checks(&database, "61 minutes").await;
    let page = elsewhere.get("/api/v1/session").await;
    assert_eq!(page.json()["error"]["code"], "github_unavailable");

    // With GitHub back, nothing is lost, also when the token has expired in the meantime.
    github.advance_time(TimeDelta::hours(9));
    assert_eq!(browser.session().await["status"], "signed_in");
    assert_eq!(elsewhere.session().await["status"], "signed_in");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn signing_out_also_ends_the_token_on_github(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let old = browser.cookies.clone();
    let person = signed_in(&state, &browser).await;
    assert_eq!(login(&person).await.unwrap(), "alice");

    // Signing in again replaces the session.
    browser.sign_in("bob", "/auth/sign-in").await;
    assert_eq!(session_count(&database).await, 1);
    assert_eq!(login(&person).await, Err(ErrorCode::NotSignedIn));
    assert_eq!(browser.session().await["person"]["login"], "bob");
    let mut thief = Browser::new(&state);
    thief.cookies = old;
    assert_eq!(thief.session().await["status"], "signed_out");

    let copy = browser.cookies.clone();
    assert_eq!(browser.send("DELETE", "/api/v1/session").await.status, StatusCode::NO_CONTENT);
    assert!(browser.cookies.is_empty());
    assert_eq!(session_count(&database).await, 0);
    thief.cookies = copy;
    assert_eq!(thief.session().await["status"], "signed_out");
    // Once more does no harm.
    assert_eq!(browser.send("DELETE", "/api/v1/session").await.status, StatusCode::NO_CONTENT);
    assert_eq!(github.sign_in_count(), 0);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn many_requests_refresh_a_token_once(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    // Two copies of the backend, which share only the database.
    let gate = TokenGate::start(&github).await;
    let copies = [gate.backend(&github, &database), gate.backend(&github, &database)];
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;

    for _ in 0..3 {
        // Both clocks move on, so the old token really has expired.
        github.advance_time(TimeDelta::hours(9));
        expire_tokens(&database).await;
        let mut requests = tokio::task::JoinSet::new();
        for number in 0..12 {
            let person = signed_in(&copies[number % 2], &browser).await;
            requests.spawn(async move { login(&person).await });
        }
        // GitHub accepts a refresh token once, so a second refresh would sign alice out.
        for result in requests.join_all().await {
            assert_eq!(result.unwrap(), "alice");
        }
        assert_eq!(gate.calls(), 1);
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_slow_github_leaves_database_connections_for_others(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let gate = TokenGate::start(&github).await;
    let options = PgPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(2));
    let small = options.connect_with((*database.connect_options()).clone()).await.unwrap();
    let copy = gate.backend(&github, &small);

    let mut requests = tokio::task::JoinSet::new();
    gate.open.forget_permits(1000);
    let mut browsers = Vec::new();
    for _ in 0..6 {
        let mut browser = Browser::new(&state);
        browser.sign_in("alice", "/auth/sign-in").await;
        browsers.push(browser);
    }
    github.advance_time(TimeDelta::hours(9));
    expire_tokens(&database).await;
    for browser in &browsers {
        for _ in 0..5 {
            let person = signed_in(&copy, browser).await;
            requests.spawn(async move { login(&person).await });
        }
    }
    gate.wait_for_call().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let health = Browser::new(&copy).get("/health").await;
    assert_eq!(health.status, StatusCode::OK);

    gate.open.add_permits(1000);
    for result in requests.join_all().await {
        assert_eq!(result.unwrap(), "alice");
    }
    assert_eq!(gate.calls(), browsers.len());
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn access_checks_do_not_wait_for_a_slow_refresh(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let options = PgPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(2));
    let small = options.connect_with((*database.connect_options()).clone()).await.unwrap();
    // An address that takes connections and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut settings = settings(&github);
    settings.github.web_internal = format!("http://{}", silent.local_addr().unwrap());
    let copy = AppState::new(small, settings);
    let mut browsers = Vec::new();
    for _ in 0..4 {
        let mut browser = Browser::new(&state);
        browser.sign_in("alice", "/auth/sign-in").await;
        browsers.push(browser);
    }
    expire_tokens(&database).await;
    age_checks(&database, "11 minutes").await;

    // Each refresh holds a connection. The check goes on with the old token after two seconds.
    join_all(browsers.iter().map(|browser| signed_in(&copy, browser))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let health = Browser::new(&copy).get("/health").await;
    assert_eq!(health.status, StatusCode::OK);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_token_that_github_refuses_early_is_refreshed(database: PgPool) {
    let github = github().await;
    let (state, app) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let person = signed_in(&state, &browser).await;

    // Our clock says that the token is still good.
    github.advance_time(TimeDelta::hours(9));
    let requests = [login(&person), login(&person), login(&person)];
    for result in join_all(requests).await {
        assert_eq!(result.unwrap(), "alice");
    }

    // Alice removes the app on GitHub, so the session is over.
    github.revoke_authorization(app.id, "alice");
    assert_eq!(login(&person).await, Err(ErrorCode::NotSignedIn));
    assert_eq!(browser.session().await["status"], "signed_out");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_dropped_request_does_not_lose_the_new_token(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let gate = TokenGate::start(&github).await;
    let person = signed_in(&gate.backend(&github, &database), &browser).await;
    github.advance_time(TimeDelta::hours(9));
    expire_tokens(&database).await;

    gate.open.forget_permits(1000);
    let request = tokio::spawn(async move { login(&person).await });
    gate.wait_for_call().await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    gate.open.add_permits(1000);

    // This copy waits for the lock, and finds the new token.
    let person = signed_in(&state, &browser).await;
    assert_eq!(login(&person).await.unwrap(), "alice");
    assert_eq!(gate.calls(), 1);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_token_that_still_works_is_used_while_a_refresh_is_slow(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    // An address that takes connections and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut settings = settings(&github);
    settings.github.web_internal = format!("http://{}", silent.local_addr().unwrap());
    let person = signed_in(&AppState::new(database.clone(), settings), &browser).await;
    expire_tokens(&database).await;
    let answer = tokio::time::timeout(Duration::from_secs(6), login(&person)).await;
    assert_eq!(answer.unwrap().unwrap(), "alice");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_dead_copy_of_the_backend_does_not_sign_anyone_out(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let person = signed_in(&state, &browser).await;
    github.advance_time(TimeDelta::hours(9));

    // Holds the lock and does nothing.
    let mut dead = database.begin().await.unwrap();
    sqlx::query("select 1 from sessions for update").execute(&mut *dead).await.unwrap();
    assert_eq!(login(&person).await, Err(ErrorCode::GithubUnavailable));
    dead.rollback().await.unwrap();
    assert_eq!(login(&person).await.unwrap(), "alice");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn trouble_at_github_does_not_sign_anyone_out(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let gate = TokenGate::start(&github).await;
    gate.failing.store(true, Ordering::Relaxed);
    let person = signed_in(&gate.backend(&github, &database), &browser).await;

    // About to expire, but it still works.
    expire_tokens(&database).await;
    assert_eq!(login(&person).await.unwrap(), "alice");
    assert_eq!(gate.calls(), 1);

    // GitHub refuses the token, although our clock says that it is good, or nearly expired, or not.
    github.advance_time(TimeDelta::hours(9));
    for when in ["now() + interval '1 hour'", "now() + interval '1 minute'", "now()"] {
        let query = format!("update sessions set access_expires_at = {when}");
        sqlx::query(sqlx::AssertSqlSafe(query)).execute(&database).await.unwrap();
        assert_eq!(login(&person).await, Err(ErrorCode::GithubUnavailable), "{when}");
    }
    gate.failing.store(false, Ordering::Relaxed);
    assert_eq!(login(&person).await.unwrap(), "alice");

    // A GitHub that does not accept the app is the operator's problem, so the session stays.
    let elsewhere = AppState::new(database.clone(), settings(&self::github().await));
    expire_tokens(&database).await;
    let person = signed_in(&elsewhere, &browser).await;
    assert_eq!(login(&person).await, Err(ErrorCode::Internal));
    assert_eq!(browser.session().await["status"], "signed_in");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_renamed_organization_keeps_its_app(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let check = async || {
        let app = GitHubApp::load(&state).await.unwrap().unwrap();
        app.check_organization(&state).await.map(|()| app.organization)
    };
    sqlx::query("update github_app set organization = 'before'").execute(&database).await.unwrap();
    assert_eq!(check().await.unwrap(), "before");
    assert_eq!(check().await.unwrap(), "acme");

    let query = "update github_app set organization = 'before', organization_id = 2";
    sqlx::query(query).execute(&database).await.unwrap();
    assert!(check().await.unwrap_err().to_string().contains("GITHUB_ORG is acme"));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn moved_things_are_found_but_only_on_github(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;

    // An API that sends every path but one elsewhere.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let to = |location: String| {
        let body = Json(json!({ "message": "Moved Permanently" }));
        get(async move || (StatusCode::MOVED_PERMANENTLY, [("location", location)], body))
    };
    let router = Router::new()
        .route("/api/old", to(format!("{url}api/new")))
        .route("/api/away", to(format!("{}/user", github.urls().api)))
        .route("/api/lookalike", to(format!("{url}api.evil.example/x")))
        .route("/api/loop", to(format!("{url}api/loop")))
        .route("/api/new", get(async || Json(json!({ "name": "web" }))));
    tokio::spawn(async move { axum::serve(listener, router).await });

    let moved = Settings { github: GitHubUrls::simulated(&url, &url), ..settings(&github) };
    let person = signed_in(&AppState::new(database, moved), &browser).await;
    assert_eq!(person.get::<Value>("/old").await.unwrap(), json!({ "name": "web" }));
    for path in ["/away", "/lookalike", "/loop"] {
        let error = person.get::<Value>(path).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Internal, "{path}");
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn sessions_end_after_their_time(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let person = signed_in(&state, &browser).await;
    let end = "update sessions set expires_at = now() - interval '1 second'";
    sqlx::query(end).execute(&database).await.unwrap();
    assert_eq!(browser.session().await["status"], "signed_out");
    assert_eq!(login(&person).await, Err(ErrorCode::NotSignedIn));
    Browser::new(&state).sign_in("bob", "/auth/sign-in").await;
    assert_eq!(session_count(&database).await, 1);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_page_that_shows_someone_else_is_refused(database: PgPool) {
    let github = github().await;
    let (state, _) = registered(&github, &database).await;
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    let alice = browser.session().await["person"]["id"].to_string();
    browser.sign_in("bob", "/auth/sign-in").await;
    let bob = browser.session().await["person"]["id"].to_string();

    let app = Router::new()
        .route("/", any(async |person: SignedIn| person.person.login))
        .with_state(state.clone());
    let cookie = browser.cookie_header();
    for (method, person, cookie, expected) in [
        ("GET", None, &cookie, Ok(StatusCode::OK)),
        ("GET", Some(&bob), &cookie, Ok(StatusCode::OK)),
        ("GET", Some(&alice), &cookie, Err("person_changed")),
        ("POST", Some(&bob), &cookie, Ok(StatusCode::OK)),
        ("POST", Some(&alice), &cookie, Err("person_changed")),
        ("POST", None, &cookie, Err("invalid_request")),
        ("POST", Some(&bob), &String::new(), Err("not_signed_in")),
    ] {
        let mut request = Request::builder().method(method).uri("/").header("cookie", cookie);
        if let Some(person) = person {
            request = request.header("x-custom-ui-person", person);
        }
        let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        match expected {
            Ok(expected) => assert_eq!((status, &body[..]), (expected, &b"bob"[..])),
            Err(code) => assert!(String::from_utf8_lossy(&body).contains(code), "{method} {code}"),
        }
    }
}

/// A built frontend with a plugin, in a folder of its own.
fn frontend() -> Frontend {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("frontend-{count}"));
    fs::create_dir_all(folder.join("assets")).unwrap();
    fs::write(folder.join("index.html"), "<p>the page with acme-plugin</p>").unwrap();
    fs::write(folder.join("assets/acme-plugin.js"), "acmePlugin()").unwrap();
    Frontend::open(&folder).unwrap()
}

/// What the backend answers itself, also when the frontend has a page for everything else.
async fn expect_other_answers(browser: &mut Browser) {
    let missing = ["/api/missing", "/webhooks/missing", "/auth/missing", "/health/missing"];
    let missing = missing.map(|path| ("GET", path));
    for (method, path) in missing.into_iter().chain([("POST", "/"), ("DELETE", "/assets/x.js")]) {
        let page = browser.send(method, path).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(page.json()["error"]["code"], "not_found");
    }
}

/// What someone without a session gets for the frontend's addresses, whether they exist or not.
async fn expect_nothing_from_frontend(browser: &mut Browser) {
    for path in [
        "/",
        "/index.html",
        "/assets/acme-plugin.js",
        "/assets/missing.js",
        "/%61ssets/acme-plugin.js",
        "//assets/acme-plugin.js",
        "/auth/../index.html",
        "/releases?tab=1",
    ] {
        for method in ["GET", "HEAD"] {
            let page = browser.send(method, path).await;
            if path.starts_with("/auth/") {
                assert_eq!(page.status, StatusCode::NOT_FOUND);
            } else {
                let return_to: String =
                    url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
                assert_eq!(page.location(), format!("/auth/signed-out?returnTo={return_to}"));
                assert_eq!(page.text, "");
                assert_eq!(page.headers["cache-control"], "no-store");
                assert!(!page.headers.contains_key("last-modified"));
            }
            assert!(!page.text.contains("lugin"), "{}", page.text);
        }
    }
    expect_other_answers(browser).await;
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn only_signed_in_people_get_the_frontend(database: PgPool) {
    let github = github().await;
    registered(&github, &database).await;
    let settings = Settings { frontend: Some(frontend()), ..settings(&github) };
    let state = AppState::new(database.clone(), settings);
    let mut browser = Browser::new(&state);

    expect_nothing_from_frontend(&mut browser).await;
    let signed_out = browser.get("/auth/signed-out?returnTo=%2Freleases%3Ftab%3D1").await;
    assert_eq!(signed_out.status, StatusCode::OK);
    assert!(signed_out.text.contains("href=\"/auth/sign-in?returnTo=%2Freleases%3Ftab%3D1\""));
    assert!(!signed_out.text.contains("lugin"));
    assert_eq!(signed_out.headers["cache-control"], "no-store");
    let elsewhere = browser.get("/auth/signed-out?returnTo=%2F%2Fevil.example").await;
    assert!(elsewhere.text.contains("href=\"/auth/sign-in?returnTo=%2F\""));

    // Eve has a GitHub account, but cannot see the organization.
    let refused = browser.sign_in("eve", "/auth/sign-in").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    expect_nothing_from_frontend(&mut browser).await;

    browser.sign_in("alice", "/auth/sign-in").await;
    for path in ["/", "/index.html", "/releases?tab=1", "/authors", "/releases/v1.js", "//assets"] {
        let page = browser.get(path).await;
        assert_eq!(
            (page.status, &*page.text),
            (StatusCode::OK, "<p>the page with acme-plugin</p>")
        );
        assert_eq!(page.headers["cache-control"], "no-store");
        assert_eq!(page.headers["content-security-policy"], "frame-ancestors 'none'");
        assert_eq!(page.headers["cross-origin-resource-policy"], "same-origin");
    }
    let script = browser.get("/assets/acme-plugin.js").await;
    assert_eq!((script.status, &*script.text), (StatusCode::OK, "acmePlugin()"));
    assert_eq!(script.headers["content-type"], "text/javascript");
    assert_eq!(script.headers["cache-control"], "no-store");
    assert_eq!(browser.get("/assets/missing.js").await.status, StatusCode::NOT_FOUND);
    assert_eq!(browser.get("/assets").await.status, StatusCode::OK);
    let head = browser.send("HEAD", "/").await;
    assert_eq!((head.status, &*head.text), (StatusCode::OK, ""));
    expect_other_answers(&mut browser).await;
    assert_eq!(browser.get("/auth/signed-out?returnTo=%2Fx").await.location(), "/x");

    // The cookie can live on in another program after signing out.
    let old = browser.cookies.clone();
    browser.send("DELETE", "/api/v1/session").await;
    expect_nothing_from_frontend(&mut browser).await;
    browser.cookies = old;
    expect_nothing_from_frontend(&mut browser).await;

    // Bob leaves the organization, and the last check of that is no longer recent.
    browser.sign_in("bob", "/auth/sign-in").await;
    assert_eq!(browser.get("/assets/acme-plugin.js").await.status, StatusCode::OK);
    github.set_membership("bob", Membership::None);
    age_checks(&database, "11 minutes").await;
    expect_nothing_from_frontend(&mut browser).await;
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn nobody_gets_the_frontend_when_sessions_cannot_be_checked(database: PgPool) {
    let github = github().await;
    registered(&github, &database).await;
    let settings = Settings { frontend: Some(frontend()), ..settings(&github) };
    let state = AppState::new(database.clone(), settings);
    let mut browser = Browser::new(&state);
    browser.sign_in("alice", "/auth/sign-in").await;
    assert_eq!(browser.get("/").await.status, StatusCode::OK);

    sqlx::query("alter table sessions rename to gone").execute(&database).await.unwrap();
    for path in ["/", "/assets/acme-plugin.js", "/auth/signed-out"] {
        let page = browser.get(path).await;
        assert_eq!(page.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!page.text.contains("lugin"));
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_new_frontend_can_be_published_by_switching_a_link(database: PgPool) {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("frontend-link");
    let _ = fs::remove_dir_all(&folder);
    let link = folder.join("current");
    let publish = |version: &str| {
        fs::create_dir_all(folder.join(version)).unwrap();
        fs::write(folder.join(version).join("index.html"), version).unwrap();
        let _ = fs::remove_file(&link);
        symlink(folder.join(version), &link).unwrap();
    };
    publish("first");

    let github = github().await;
    registered(&github, &database).await;
    let settings = Settings { frontend: Some(Frontend::open(&link).unwrap()), ..settings(&github) };
    let mut browser = Browser::new(&AppState::new(database, settings));
    browser.sign_in("alice", "/auth/sign-in").await;
    assert_eq!(browser.get("/").await.text, "first");
    publish("second");
    assert_eq!(browser.get("/").await.text, "second");
}
