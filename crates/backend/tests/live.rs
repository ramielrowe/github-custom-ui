//! Follows changes from the simulated GitHub, through webhooks and the database, to a browser.

mod support;

use axum::{
    body::{Body, BodyDataStream, Bytes},
    extract::Request,
    http::StatusCode,
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use backend::{
    AppState, app,
    config::Settings,
    database::Database,
    github::{GitHubUrls, Tokens},
    github_app::{GitHubApp, Registration},
    sessions::{self, Account},
    webhooks::replay::{replay_failed, update_address},
};
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::{StreamExt, stream};
use github_simulator::{App, AppInput, RepoInput, Role, Simulator};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use support::database::{ago, execute_at, on, on_both};
use tokio::{net::TcpListener, time::timeout};
use tower::ServiceExt;
use url::Url;

const CI: &str = ".github/workflows/ci.yml";
const WORKFLOW: &str = "on: workflow_dispatch
jobs:
  deploy:
    environment: production
    steps:
      - run: ./deploy.sh
";

struct Setup {
    github: Simulator,
    /// Two copies of the backend. GitHub's webhooks reach only the first.
    copies: [AppState; 2],
    app: App,
    /// While this is set, webhooks do not get through to the backend.
    broken: Arc<AtomicBool>,
}

fn backend(database: &Database, github: &Url, webhook_url: &str) -> AppState {
    let settings = Settings {
        public_url: "https://ci.example.com".parse().unwrap(),
        webhook_url: Some(webhook_url.parse().unwrap()),
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github: GitHubUrls::simulated(github, github),
        redis: None,
        frontend: None,
        disabled_actions: Vec::new(),
    };
    AppState::new(database.clone(), settings)
}

/// Alice can see both repos, and Bob only `api`.
async fn setup(database: &Database) -> Setup {
    let github = Simulator::start("acme").await;
    github.add_user("alice");
    github.add_user("bob");
    let files = [(CI, WORKFLOW)];
    let both = [("alice", Role::Write), ("bob", Role::Read)];
    github.add_repo("web", RepoInput { private: true, access: &both[..1], files: &files });
    github.add_repo("api", RepoInput { private: true, access: &both, files: &files });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let webhook_url = format!("http://{}/webhooks/github", listener.local_addr().unwrap());
    let url = Url::parse(&github.urls().web).unwrap();
    let copies = [(); 2].map(|()| backend(database, &url, &webhook_url));

    let input = AppInput::for_tests("https://ci.example.com/auth/callback", &webhook_url);
    let github_app = github.add_app(input);
    let registration = json!({
        "id": github_app.id, "slug": github_app.slug, "client_id": github_app.client_id,
        "client_secret": github_app.client_secret, "pem": github_app.private_key_pem(),
        "webhook_secret": github_app.webhook.secret, "owner": { "id": 1, "login": "acme" },
    });
    let registration: Registration = serde_json::from_value(registration).unwrap();
    assert!(GitHubApp::save(&copies[0], &registration).await.unwrap());

    let broken = Arc::new(AtomicBool::new(false));
    let is_broken = broken.clone();
    let gate = from_fn(move |request: Request, next: Next| {
        let is_broken = is_broken.load(Ordering::Relaxed);
        async move {
            if is_broken {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            next.run(request).await
        }
    });
    let router = app(copies[0].clone()).layer(gate);
    tokio::spawn(async move { axum::serve(listener, router).await });
    github.install(github_app.id, "alice", None);
    github.webhooks_sent().await;
    Setup { github, copies, app: github_app, broken }
}

impl Setup {
    async fn sign_in(&self, login: &str) -> String {
        let app = GitHubApp::load(&self.copies[0]).await.unwrap().unwrap();
        let tokens = self.github.sign_in(self.app.id, login);
        let tokens = Tokens {
            access_token: tokens.access_token,
            expires_in: Some(28_800),
            refresh_token: Some(tokens.refresh_token),
        };
        let avatar_url = "https://avatars.example.com/1".to_owned();
        let person = Account { id: 1, login: login.to_owned(), avatar_url };
        let cookie = sessions::create(&self.copies[0], &app, person, tokens).await.unwrap();
        format!("__Host-custom-ui-session={cookie}")
    }

    /// Opens the stream at the second copy of the backend.
    async fn follow(&self, cookie: &str) -> Signals {
        let response = get_signals(&self.copies[1], cookie).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(response.headers()["cache-control"], "no-store");
        Signals { body: response.into_body().into_data_stream() }
    }

    /// Starts passing on changes at the second copy, and waits until it works.
    async fn listen(&self) {
        let mut signals = self.follow(&self.sign_in("alice").await).await;
        let copy = &self.copies[1];
        tokio::spawn(copy.live.clone().listen(copy.database.clone()));
        assert_eq!(signals.next().await, Some(json!({ "type": "refresh" })));
    }

    fn run(&self, repo: &str) -> u64 {
        self.github.dispatch(repo, CI, "main", "alice")
    }
}

async fn get_signals(state: &AppState, cookie: &str) -> Response {
    let request = Request::get("/api/v1/signals").header("cookie", cookie);
    app(state.clone()).oneshot(request.body(Body::empty()).unwrap()).await.unwrap()
}

struct Signals {
    body: BodyDataStream,
}

impl Signals {
    /// Gives none when the stream ends.
    async fn next(&mut self) -> Option<Value> {
        loop {
            let wait = timeout(Duration::from_secs(10), self.body.next()).await;
            let part: Bytes = wait.expect("a signal")?.unwrap();
            let text = std::str::from_utf8(&part).unwrap();
            if let Some(data) = text.strip_prefix("data: ") {
                return Some(serde_json::from_str(data.strip_suffix("\n\n").unwrap()).unwrap());
            }
        }
    }

    async fn is_silent(&mut self) -> bool {
        timeout(Duration::from_millis(300), self.next()).await.is_err()
    }
}

/// Makes timers go off, without waiting for them. The database gets a moment now and then, so that the
/// backend does not take it for dead.
async fn pass_time(seconds: u64) {
    for _ in 0..seconds.div_ceil(10) {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn repo(name: &str) -> Value {
    json!({ "owner": "acme", "name": name })
}

async fn people_hear_only_about_repos_that_they_can_see(database: Database) {
    let setup = setup(&database).await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    let mut bob = setup.follow(&setup.sign_in("bob").await).await;

    let run = setup.run("web");
    let first = json!({ "type": "run", "repo": repo("web"), "runId": run });
    assert_eq!(alice.next().await, Some(first));
    setup.github.finish(run);
    setup.github.webhooks_sent().await;
    let mut seen = Vec::new();
    while !seen.contains(&json!("deployment")) {
        let signal = alice.next().await.unwrap();
        assert_eq!(signal["repo"], repo("web"));
        if signal["type"] == "deployment" {
            assert_eq!(signal["environment"], "production");
        }
        seen.push(signal["type"].clone());
    }
    assert!(seen.contains(&json!("job")));

    // The first thing that Bob hears is about the other repo.
    let run = setup.run("api");
    let signal = json!({ "type": "run", "repo": repo("api"), "runId": run });
    assert_eq!(bob.next().await, Some(signal));

    // Someone who loses a repo hears about it no more, at the latest when the list is loaded again.
    setup.github.webhooks_sent().await;
    while !bob.is_silent().await {}
    while !alice.is_silent().await {}
    setup.github.set_access("api", "bob", None);
    pass_time(TEN_MINUTES).await;
    let run = setup.run("api");
    let signal = json!({ "type": "run", "repo": repo("api"), "runId": run });
    assert_eq!(alice.next().await, Some(signal));
    assert!(bob.is_silent().await);
}

async fn the_run_of_an_approval_changes_the_approval_too(database: Database) {
    let setup = setup(&database).await;
    setup.listen().await;
    let run = setup.run("web");
    setup.github.webhooks_sent().await;
    let alice = setup.sign_in("alice").await;
    let request = Request::get("/api/v1/repos/acme/web").header("cookie", &alice);
    let request = request.body(Body::empty()).unwrap();
    let response = app(setup.copies[0].clone()).oneshot(request).await.unwrap();
    let web = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let web: Value = serde_json::from_slice(&web).unwrap();
    let id: i64 = on!(&database, pool => sqlx::query_scalar(
        "insert into approvals (repo_id, repo_owner, repo_name, environment, environment_key,
            sha, state, run_id, requested_by_id, requested_by_login, requested_by_avatar,
            decided_by_id, decided_at, requested_at, updated_at)
         values ($1, 'acme', 'web', 'production', 'production', 'x', 'approved', $2, 1, 'a', 'a',
            2, $3, $3, $3)
         returning id",
    )
    .bind(web["id"].as_i64())
    .bind(i64::try_from(run).unwrap())
    .bind(Utc::now())
    .fetch_one(pool)
    .await)
    .unwrap();

    let mut signals = setup.follow(&alice).await;
    setup.github.finish(run);
    let expected = json!({ "type": "approval", "repo": repo("web"), "approvalId": id.to_string() });
    while signals.next().await.unwrap() != expected {}
}

const TEN_MINUTES: u64 = 10 * 60;

async fn everyone_hears_when_the_app_gets_other_repos(database: Database) {
    let setup = setup(&database).await;
    setup.github.install(setup.app.id, "alice", Some(&["api"]));
    setup.github.webhooks_sent().await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    setup.run("api");
    assert_eq!(alice.next().await.unwrap()["repo"], repo("api"));
    setup.github.webhooks_sent().await;
    while !alice.is_silent().await {}
    pass_time(40).await;

    setup.github.install(setup.app.id, "alice", None);
    assert_eq!(alice.next().await, Some(json!({ "type": "access" })));
    setup.run("web");
    assert_eq!(alice.next().await.unwrap()["repo"], repo("web"));
}

async fn many_changes_of_access_do_not_use_up_the_hourly_limit(database: Database) {
    let setup = setup(&database).await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    setup.github.set_rate_limit(10);
    for _ in 0..15 {
        setup.github.install(setup.app.id, "alice", None);
        setup.run("web");
    }
    setup.github.webhooks_sent().await;
    while !alice.is_silent().await {}
    // What was left out is made up for, which needs the list of repos.
    pass_time(60).await;
    assert_eq!(alice.next().await, Some(json!({ "type": "refresh" })));
    setup.run("web");
    assert_eq!(alice.next().await.unwrap()["repo"], repo("web"));
}

async fn nothing_is_passed_on_while_github_does_not_say_who_can_see_it(database: Database) {
    let setup = setup(&database).await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    setup.github.set_rate_limit(0);
    setup.run("web");
    setup.github.webhooks_sent().await;
    assert!(alice.is_silent().await);

    setup.github.set_rate_limit(5000);
    assert!(alice.is_silent().await);
    pass_time(TEN_MINUTES + 60).await;
    assert_eq!(alice.next().await, Some(json!({ "type": "refresh" })));
    assert!(alice.is_silent().await);
}

async fn a_stream_ends_with_the_session_and_with_the_backend(database: Database) {
    let setup = setup(&database).await;
    assert_eq!(get_signals(&setup.copies[1], "").await.status(), StatusCode::UNAUTHORIZED);

    let (alice, bob) = (setup.sign_in("alice").await, setup.sign_in("bob").await);
    let mut signals = setup.follow(&alice).await;
    let mut others = setup.follow(&bob).await;
    let sign_out = Request::delete("/api/v1/session").header("cookie", &alice);
    let sign_out = sign_out.header("x-custom-ui", "1").body(Body::empty()).unwrap();
    let response = app(setup.copies[0].clone()).oneshot(sign_out).await.unwrap();
    assert!(response.status().is_success());
    pass_time(70).await;
    assert_eq!(signals.next().await, None);
    assert!(others.is_silent().await);

    setup.copies[1].live.stop();
    assert_eq!(others.next().await, None);
    assert_eq!(setup.follow(&bob).await.next().await, None);
}

#[sqlx::test(migrator = "backend::database::POSTGRES_MIGRATIONS")]
async fn a_lost_database_connection_leads_to_a_refresh(pool: PgPool) {
    let database = Database::from(pool.clone());
    let setup = setup(&database).await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    let ended: i64 = sqlx::query_scalar(
        "select count(pg_terminate_backend(pid)) from pg_stat_activity
         where datname = current_database() and query like 'LISTEN%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ended, 1);
    assert_eq!(alice.next().await, Some(json!({ "type": "refresh" })));
    setup.run("web");
    assert_eq!(alice.next().await.unwrap()["type"], "run");
}

async fn webhooks_need_a_good_signature(database: Database) {
    let setup = setup(&database).await;
    setup.listen().await;
    let mut alice = setup.follow(&setup.sign_in("alice").await).await;
    let secret = setup.app.webhook.secret.as_str();
    let body = r#"{"action":"added"}"#;
    let sign = |secret: &str, body: &str| {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    };
    let send = async |signature: Option<String>, body: String| {
        let mut request =
            Request::post("/webhooks/github").header("x-github-event", "installation_repositories");
        if let Some(signature) = signature {
            request = request.header("x-hub-signature-256", signature);
        }
        let request = request.body(Body::from(body)).unwrap();
        app(setup.copies[0].clone()).oneshot(request).await.unwrap().status()
    };
    for signature in [
        None,
        Some(String::new()),
        Some("sha256=".to_owned()),
        Some("sha256=xyz".to_owned()),
        Some(sign("guess", body)),
        Some(sign("", body)),
        Some(sign(secret, "something else")),
        Some(sign(secret, body).replace("sha256=", "sha1=")),
    ] {
        assert_eq!(send(signature, body.to_owned()).await, StatusCode::UNAUTHORIZED);
    }
    let large = " ".repeat(3 * 1024 * 1024);
    let status = send(Some(sign(secret, &large)), large).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(alice.is_silent().await);

    assert_eq!(send(Some(sign(secret, body)), body.to_owned()).await, StatusCode::OK);
    assert_eq!(alice.next().await, Some(json!({ "type": "access" })));

    GitHubApp::forget(&setup.copies[0].database).await.unwrap();
    let status = send(Some(sign(secret, body)), body.to_owned()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

async fn an_unfinished_webhook_is_given_up(database: Database) {
    let setup = setup(&database).await;
    let request = Request::post("/webhooks/github")
        .header("x-hub-signature-256", format!("sha256={}", "0".repeat(64)))
        .body(Body::from_stream(stream::pending::<Result<Bytes, std::io::Error>>()));
    let answer = tokio::spawn(app(setup.copies[0].clone()).oneshot(request.unwrap()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!answer.is_finished());
    pass_time(20).await;
    let answer = timeout(Duration::from_secs(5), answer).await.unwrap().unwrap().unwrap();
    assert_eq!(answer.status(), StatusCode::REQUEST_TIMEOUT);
}

async fn failed_webhooks_are_sent_again(database: Database) {
    let setup = setup(&database).await;
    let [state, other] = &setup.copies;
    let sent = || setup.github.deliveries().len();
    let later = |minutes| Utc::now() + TimeDelta::minutes(minutes);

    let before = sent();
    setup.broken.store(true, Ordering::Relaxed);
    setup.github.advance_time(TimeDelta::minutes(-90));
    setup.run("web");
    setup.github.webhooks_sent().await;
    let too_old = sent() - before;
    setup.github.advance_time(TimeDelta::minutes(90));
    setup.run("web");
    setup.github.webhooks_sent().await;
    let failed = sent() - before - too_old;
    setup.broken.store(false, Ordering::Relaxed);

    // GitHub gives times in whole seconds, so this must not be in the same one.
    let query = "update github_app set webhooks_checked_at = $1";
    execute_at(&database, query, ago(TimeDelta::minutes(1))).await;
    // It is too early for the next check.
    replay_failed(state, later(2)).await.unwrap();
    setup.github.webhooks_sent().await;
    assert_eq!(sent() - before, too_old + failed);

    let (first, second) =
        tokio::join!(replay_failed(state, later(10)), replay_failed(other, later(10)));
    first.and(second).unwrap();
    setup.github.webhooks_sent().await;
    let again = setup.github.deliveries().split_off(before + too_old + failed);
    assert_eq!(again.len(), failed);
    assert!(again.iter().all(|each| each.redelivery && each.status_code == 200));

    replay_failed(state, later(20)).await.unwrap();
    setup.github.webhooks_sent().await;
    assert_eq!(sent() - before, too_old + 2 * failed);
}

async fn a_webhook_that_never_arrives_is_given_up(database: Database) {
    let setup = setup(&database).await;
    setup.broken.store(true, Ordering::Relaxed);
    let before = setup.github.deliveries().len();
    setup.run("web");
    setup.github.webhooks_sent().await;
    let webhooks = setup.github.deliveries().len() - before;
    let mut attempts = Vec::new();
    for _ in 0..4 {
        // Looks at all attempts so far, and not only at those since the last check.
        let query = "update github_app set webhooks_checked_at = $1";
        execute_at(&database, query, ago(TimeDelta::minutes(30))).await;
        let later = Utc::now() + TimeDelta::minutes(2);
        replay_failed(&setup.copies[0], later).await.unwrap();
        setup.github.webhooks_sent().await;
        attempts.push((setup.github.deliveries().len() - before) / webhooks);
    }
    // Only the first three attempts lead to another one.
    assert_eq!(attempts, [2, 4, 7, 10]);
}

async fn a_replay_goes_on_where_github_stopped_answering(database: Database) {
    let setup = setup(&database).await;
    let nowhere = Url::parse("http://127.0.0.1:1").unwrap();
    let state = backend(&database, &nowhere, "https://ci.example.com/webhooks/github");
    let checked_at = async || -> DateTime<Utc> {
        let query = "select webhooks_checked_at from github_app";
        on!(&database, pool => sqlx::query_scalar(query).fetch_one(pool).await).unwrap()
    };
    let before = checked_at().await;
    let later = Utc::now() + TimeDelta::minutes(10);
    assert!(replay_failed(&state, later).await.is_err());
    assert_eq!(checked_at().await, before);
    replay_failed(&setup.copies[0], later).await.unwrap();
    assert!(checked_at().await > before);
}

async fn github_learns_a_new_address_for_webhooks(database: Database) {
    let setup = setup(&database).await;
    let hook = || {
        let saved: Value = serde_json::from_str(&setup.github.save_apps()).unwrap();
        saved["apps"][setup.app.id.to_string()]["webhook"].clone()
    };
    let before = hook();
    update_address(&setup.copies[0]).await.unwrap();
    assert_eq!(hook(), before);

    let url = Url::parse(&setup.github.urls().web).unwrap();
    let moved = backend(&database, &url, "https://new.example.com/hook");
    update_address(&moved).await.unwrap();
    assert_eq!(hook()["url"], "https://new.example.com/hook");
    assert_eq!(hook()["secret"], before["secret"]);
}

on_both! {
    people_hear_only_about_repos_that_they_can_see,
    the_run_of_an_approval_changes_the_approval_too,
    everyone_hears_when_the_app_gets_other_repos,
    many_changes_of_access_do_not_use_up_the_hourly_limit,
    nothing_is_passed_on_while_github_does_not_say_who_can_see_it,
    a_stream_ends_with_the_session_and_with_the_backend,
    webhooks_need_a_good_signature,
    an_unfinished_webhook_is_given_up,
    failed_webhooks_are_sent_again,
    a_webhook_that_never_arrives_is_given_up,
    a_replay_goes_on_where_github_stopped_answering,
    github_learns_a_new_address_for_webhooks,
}
