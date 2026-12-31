//! Lets jobs publish live data, with GitHub's token and the pass that they get for it, and reads it as
//! people do. Most tests run with the data in memory and in Redis.

mod support;

use axum::{
    body::{Body, to_bytes},
    extract::Query,
    http::{Request, StatusCode},
    routing::get,
};
use backend::{AppState, app, database::Database, github::GitHubUrls};
use futures_util::StreamExt;
use github_simulator::{RepoInput, Role, Simulator, Status};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, process::Stdio, sync::Arc, time::Duration};
use support::{Backend, Person, app_of, settings};
use tokio::{net::TcpListener, sync::Mutex, time::timeout};
use tower::ServiceExt;

const HERE: &str = "https://ci.example.com";
const AUDIENCE: &str = "https://ci.example.com/live-data";
const CI: &str = ".github/workflows/ci.yml";
const WORKFLOW: &str = "on: workflow_dispatch
jobs:
  test: { steps: [{ run: ./test.sh }] }
  lint: { steps: [{ run: ./lint.sh }] }
";

/// The server from `compose.yaml`. IDs start again in each test, so each one has a database of its own.
fn redis(number: u8) -> redis::Client {
    let address = std::env::var("TEST_REDIS_URL").unwrap_or("redis://127.0.0.1:6379".into());
    redis::Client::open(format!("{address}/{number}")).unwrap()
}

/// Makes two tests of each function: one that keeps the data in memory and one with Redis.
macro_rules! in_both {
    ($($number:literal $test:ident,)*) => {
        $(mod $test {
            use super::*;

            #[tokio::test]
            async fn memory() {
                let (_folder, database) = support::database::sqlite().await;
                super::$test(backend(&database, None).await).await;
            }

            #[tokio::test]
            async fn redis() {
                let (_folder, database) = support::database::sqlite().await;
                let client = super::redis($number);
                let mut connection = client.get_multiplexed_async_connection().await.expect("Redis runs");
                let () = redis::cmd("FLUSHDB").query_async(&mut connection).await.unwrap();
                super::$test(backend(&database, Some(client)).await).await;
            }
        })*
    };
}

/// Alice can see both repos, and Bob only `api`.
async fn backend(database: &Database, redis: Option<redis::Client>) -> Backend {
    let github = Simulator::start("acme").await;
    github.add_user("alice");
    github.add_user("bob");
    let both = [("alice", Role::Write), ("bob", Role::Read)];
    let files = [(CI, WORKFLOW)];
    github.add_repo("web", RepoInput { private: true, access: &both[..1], files: &files });
    github.add_repo("api", RepoInput { private: true, access: &both, files: &files });
    let mut backend = support::start(database, github, vec![]).await;
    let web = backend.github.urls().web.parse().unwrap();
    let mut settings = settings(GitHubUrls::simulated(&web, &web), vec![]);
    settings.redis = redis;
    backend.state = AppState::new(database.clone(), settings);
    backend
}

/// Starts a run, and gives its ID and those of its jobs.
fn start(github: &Simulator) -> (u64, [u64; 2]) {
    let run = github.dispatch("web", CI, "main", "alice");
    github.advance(run);
    (run, jobs(github, run))
}

fn jobs(github: &Simulator, run: u64) -> [u64; 2] {
    let jobs = github.run(run).latest().jobs.iter().map(|job| job.id).collect::<Vec<_>>();
    jobs.try_into().unwrap()
}

/// Gives the status, and the body or the code of the error.
async fn post(state: &AppState, path: &str, token: &str, body: Body) -> (u16, Value) {
    let request = Request::post(path).header("authorization", format!("Bearer {token}"));
    let response = app(state.clone()).oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status().as_u16();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    (status, body.get("error").map_or(body.clone(), |error| error["code"].clone()))
}

async fn exchange(state: &AppState, token: &str) -> (u16, Value) {
    post(state, "/live-data/pass", token, Body::empty()).await
}

/// The simulated jobs run one after another, so this lets the ones before end.
async fn pass(backend: &Backend, job: u64) -> String {
    let runs = backend.github.active_runs().into_iter();
    for run in runs.filter(|run| jobs(&backend.github, *run).contains(&job)) {
        let status = || {
            let run = backend.github.run(run);
            run.latest().jobs.iter().find(|each| each.id == job).unwrap().status
        };
        while status() == Status::Queued {
            backend.github.advance(run);
        }
    }
    let token = backend.github.oidc_token(job, AUDIENCE);
    let (status, body) = exchange(&backend.state, &token).await;
    assert_eq!(status, 200, "{body}");
    body["pass"].as_str().unwrap().to_owned()
}

async fn publish(state: &AppState, pass: &str, update: Value) -> (u16, Value) {
    post(state, "/live-data", pass, Body::from(update.to_string())).await
}

async fn publishes(state: &AppState, pass: &str, update: Value) {
    assert_eq!(publish(state, pass, update).await, (204, Value::Null));
}

fn path(run: u64, attempt: u64) -> String {
    format!("/repos/acme/web/runs/{run}/live-data?attempt={attempt}")
}

/// The job, the name and the value of each item.
async fn read(person: &Person, path: &str) -> Vec<(u64, String, Value)> {
    let body = person.get(path).await;
    let items = body["items"].as_array().unwrap().iter();
    let items = items.map(|item| {
        assert!(item["updatedAt"].is_string());
        let name = item["name"].as_str().unwrap().to_owned();
        (item["jobId"].as_u64().unwrap(), name, item["value"].clone())
    });
    items.collect()
}

async fn each_job_has_its_own_values(backend: Backend) {
    let (github, state) = (&backend.github, &backend.state);
    let alice = backend.sign_in("alice").await;
    let (run, [test, lint]) = start(github);
    assert_eq!(read(&alice, &path(run, 1)).await, []);

    let (first, second) = (pass(&backend, test).await, pass(&backend, lint).await);
    publishes(state, &first, json!({ "tests": { "passed": 1 }, "phase": "start" })).await;
    publishes(state, &second, json!({ "tests": [1.5, "é\"\n", false] })).await;
    publishes(state, &first, json!({ "tests": { "passed": 2 } })).await;
    let named = |job: u64, name: &str, value: Value| (job, name.to_owned(), value);
    let tests = [
        named(test, "tests", json!({ "passed": 2 })),
        named(lint, "tests", json!([1.5, "é\"\n", false])),
    ];
    let phase = named(test, "phase", json!("start"));
    let mut all = [&tests[..], std::slice::from_ref(&phase)].concat();
    all.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    assert_eq!(read(&alice, &path(run, 1)).await, all);
    assert_eq!(read(&alice, &format!("{}&name=tests", path(run, 1))).await, tests);
    assert_eq!(read(&alice, &format!("{}&name=other", path(run, 1))).await, []);

    // Null removes a value, also one that is not there.
    publishes(state, &first, json!({ "tests": null, "other": null })).await;
    assert_eq!(read(&alice, &path(run, 1)).await, [phase.clone(), tests[1].clone()]);

    // Another attempt starts with nothing, and the old values stay with the old one.
    github.finish(run);
    alice.post(&format!("/repos/acme/web/runs/{run}/rerun"), json!({ "jobs": "all" })).await;
    github.advance(run);
    assert_eq!(read(&alice, &path(run, 2)).await, []);
    let [test, _] = jobs(github, run);
    let again = pass(&backend, test).await;
    publishes(state, &again, json!({ "phase": "again" })).await;
    assert_eq!(read(&alice, &path(run, 2)).await, [named(test, "phase", json!("again"))]);
    assert_eq!(read(&alice, &path(run, 1)).await, [phase, tests[1].clone()]);
}

async fn only_people_who_can_see_the_repo_can_read(backend: Backend) {
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let (run, [test, _]) = start(&backend.github);
    publishes(&backend.state, &pass(&backend, test).await, json!({ "tests": 1 })).await;
    // Alice's answer is remembered for a moment, but only for her.
    assert_eq!(read(&alice, &path(run, 1)).await.len(), 1);
    assert_eq!(bob.refused("GET", &path(run, 1), None).await, "not_found");
    // The run is not in the repo that Bob can see.
    let elsewhere = path(run, 1).replace("/web/", "/api/");
    assert_eq!(read(&bob, &elsewhere).await, []);
    assert_eq!(read(&alice, &elsewhere).await, []);
    let outside = path(run, 1).replace("/acme/", "/other/");
    assert_eq!(alice.refused("GET", &outside, None).await, "not_found");
    assert_eq!(
        alice.refused("GET", &path(run, 1).replace("?attempt=1", ""), None).await,
        "invalid_request"
    );

    let request = Request::get(format!("/api/v1{}", path(run, 1))).body(Body::empty()).unwrap();
    let response = app_of(&backend.state).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

async fn a_run_can_keep_only_so_much(backend: Backend) {
    let state = &backend.state;
    let alice = backend.sign_in("alice").await;
    let (run, [test, lint]) = start(&backend.github);
    let (first, second) = (pass(&backend, test).await, pass(&backend, lint).await);
    let large = "x".repeat(16_000);
    for number in 0..16 {
        publishes(state, &first, json!({ format!("large-{number}"): large })).await;
    }
    assert_eq!(
        publish(state, &first, json!({ "one-more": large })).await,
        (413, json!("too_large"))
    );
    // The limit is for the whole run. What replaces something, or removes it, still works.
    assert_eq!(publish(state, &second, json!({ "a": large })).await.0, 413);
    publishes(state, &first, json!({ "large-0": large })).await;
    publishes(state, &first, json!({ "large-0": null })).await;
    publishes(state, &second, json!({ "a": large })).await;
    assert_eq!(read(&alice, &path(run, 1)).await.len(), 16);

    assert_eq!(publish(state, &first, json!({ "b": "x".repeat(16_384) })).await.0, 413);
    let update = json!({ "a": large, "b": large, "c": large, "d": large, "e": large });
    assert_eq!(publish(state, &first, update).await.0, 413);
    for bad in ["", "[1]", "{", r#"{"a b":1}"#] {
        let answer = post(state, "/live-data", &first, Body::from(bad)).await;
        assert_eq!(answer, (400, json!("invalid_request")), "{bad}");
    }
}

in_both! {
    1 each_job_has_its_own_values,
    2 only_people_who_can_see_the_repo_can_read,
    3 a_run_can_keep_only_so_much,
    4 the_command_publishes_from_a_job,
}

#[tokio::test]
async fn only_jobs_of_the_organization_get_a_pass() {
    let (_folder, database) = support::database::sqlite().await;
    let backend = backend(&database, None).await;
    let (github, state) = (&backend.github, &backend.state);
    let (_, [test, _]) = start(github);
    let now = github.now().timestamp();
    for (status, wrong) in [
        (403, json!({ "repository": "other/web" })),
        (403, json!({ "repository": "acme-x/web" })),
        (403, json!({ "repository": "acme" })),
        (403, json!({ "check_run_id": null })),
        (403, json!({ "check_run_id": "x" })),
        (403, json!({ "run_id": "x" })),
        (401, json!({ "iss": "https://elsewhere.example.com" })),
        (401, json!({ "exp": now - 60 })),
        // A token for the approval step is for something else.
        (401, json!({ "aud": HERE })),
        (401, json!({ "aud": "https://elsewhere.example.com/live-data" })),
    ] {
        let token = github.oidc_token_with(test, AUDIENCE, wrong.clone());
        assert_eq!(exchange(state, &token).await.0, status, "{wrong}");
    }
    for wrong in ["", "x", "a.b.c"] {
        assert_eq!(exchange(state, wrong).await.0, 401);
    }

    // The reverse: neither the token nor the pass works for an approval.
    let token = github.oidc_token(test, AUDIENCE);
    let good = pass(&backend, test).await;
    for wrong in [&token, &good] {
        assert_eq!(post(state, "/deploy-check", wrong, Body::empty()).await.0, 401);
    }
    // For the right purpose, the approval step at least gets as far as looking for an approval.
    let deploy = github.oidc_token(test, HERE);
    assert_eq!(post(state, "/deploy-check", &deploy, Body::empty()).await.0, 403);

    // Only the pass can publish, and nobody can change it.
    let mut changed = good.clone().into_bytes();
    changed[60] = if changed[60] == b'A' { b'B' } else { b'A' };
    let alice = backend.sign_in("alice").await;
    for wrong in ["", "x", &token, &String::from_utf8(changed).unwrap(), &alice.cookie] {
        assert_eq!(publish(state, wrong, json!({ "a": 1 })).await.0, 401, "{wrong}");
    }
    let web = github.urls().web.parse().unwrap();
    let mut other = settings(GitHubUrls::simulated(&web, &web), vec![]);
    other.encryption_key = [2; 32];
    let other = AppState::new(database.clone(), other);
    assert_eq!(publish(&other, &good, json!({ "a": 1 })).await.0, 401);
    publishes(state, &good, json!({ "a": 1 })).await;
}

#[tokio::test]
async fn a_job_cannot_publish_all_the_time() {
    let (_folder, database) = support::database::sqlite().await;
    let backend = backend(&database, None).await;
    let (_, [test, lint]) = start(&backend.github);
    let (first, second) = (pass(&backend, test).await, pass(&backend, lint).await);
    tokio::time::pause();
    let burst = async || {
        let mut sent = 0;
        while publish(&backend.state, &first, json!({ "a": sent })).await.0 == 204 {
            sent += 1;
            assert!(sent <= 150);
        }
        sent
    };
    assert_eq!(burst().await, 100);
    publishes(&backend.state, &second, json!({ "a": 1 })).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(burst().await, 10);
}

/// Without Redis, several copies of the backend would each know only a part.
#[sqlx::test(migrator = "backend::database::POSTGRES_MIGRATIONS")]
async fn postgresql_needs_redis(pool: sqlx::PgPool) {
    let database = Database::from(pool);
    let off = backend(&database, None).await;
    let (run, [test, _]) = start(&off.github);
    let token = off.github.oidc_token(test, AUDIENCE);
    assert_eq!(exchange(&off.state, &token).await, (501, json!("not_implemented")));
    // Someone else learns nothing about the setup.
    let foreign = off.github.oidc_token_with(test, AUDIENCE, json!({ "repository": "other/web" }));
    assert_eq!(exchange(&off.state, &foreign).await.0, 403);
    assert_eq!(read(&off.sign_in("alice").await, &path(run, 1)).await, []);

    // Two copies with the same Redis know the same.
    let web = off.github.urls().web.parse().unwrap();
    let copy = |client: redis::Client| {
        let mut settings = settings(GitHubUrls::simulated(&web, &web), vec![]);
        settings.redis = Some(client);
        AppState::new(database.clone(), settings)
    };
    let client = redis(5);
    let mut connection = client.get_multiplexed_async_connection().await.expect("Redis runs");
    let () = redis::cmd("FLUSHDB").query_async(&mut connection).await.unwrap();
    let [one, two] = [(); 2].map(|()| copy(client.clone()));
    let (_, body) = exchange(&one, &token).await;
    publishes(&two, body["pass"].as_str().unwrap(), json!({ "a": 1 })).await;
    let alice = off.sign_in("alice").await;
    let at_one = Person { app: app_of(&one), ..alice };
    assert_eq!(read(&at_one, &path(run, 1)).await, [(test, "a".to_owned(), json!(1))]);
    let keys: Vec<String> = redis::cmd("KEYS").arg("*").query_async(&mut connection).await.unwrap();
    let ttl: i64 = redis::cmd("TTL").arg(&keys).query_async(&mut connection).await.unwrap();
    assert!(keys.len() == 1 && (86_000..=86_400).contains(&ttl), "{keys:?} {ttl}");

    // Without its Redis, everything else still works, and the error does not say where it is.
    let broken = copy(redis::Client::open("redis://127.0.0.1:1").unwrap());
    let (_, body) = exchange(&broken, &token).await;
    let answer = publish(&broken, body["pass"].as_str().unwrap(), json!({ "a": 1 })).await;
    assert_eq!(answer, (500, json!("internal")));
    let broken = Person { app: app_of(&broken), ..at_one };
    assert_eq!(broken.refused("GET", &path(run, 1), None).await, "internal");
    broken.get(&format!("/repos/acme/web/runs/{run}")).await;
}

/// Redis can restart, and a firewall can drop a connection without a word.
#[tokio::test]
async fn a_broken_connection_to_redis_is_replaced() {
    let address = std::env::var("TEST_REDIS_URL").unwrap_or("redis://127.0.0.1:6379".into());
    let server = address.trim_start_matches("redis://").to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    // Connections from before the latest change are closed, or get no answer any more.
    let (breaks, state) = tokio::sync::watch::channel(None::<bool>);
    tokio::spawn(async move {
        loop {
            let (mut inner, _) = listener.accept().await.unwrap();
            let mut outer = tokio::net::TcpStream::connect(&server).await.unwrap();
            let mut state = state.clone();
            state.mark_unchanged();
            tokio::spawn(async move {
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut inner, &mut outer) => {}
                    _ = state.changed() => {}
                }
                let is_silent = *state.borrow() == Some(true);
                if is_silent {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
    });
    let (_folder, database) = support::database::sqlite().await;
    let client = redis::Client::open(format!("redis://{proxy}/6")).unwrap();
    let backend = backend(&database, Some(client)).await;
    let alice = backend.sign_in("alice").await;
    let (run, [test, _]) = start(&backend.github);
    let pass = pass(&backend, test).await;
    publishes(&backend.state, &pass, json!({ "a": 1 })).await;
    for is_silent in [false, true] {
        breaks.send(Some(is_silent)).unwrap();
        publishes(&backend.state, &pass, json!({ "a": 2 })).await;
        breaks.send(Some(is_silent)).unwrap();
        assert_eq!(read(&alice, &path(run, 1)).await.len(), 1);
    }
}

#[tokio::test]
async fn pages_hear_about_many_updates_at_once() {
    let (_folder, database) = support::database::sqlite().await;
    let backend = backend(&database, None).await;
    let state = &backend.state;
    tokio::spawn(state.live.clone().listen(database.clone()));
    let follow = async |login: &str| {
        let person = backend.sign_in(login).await;
        let request = Request::get("/api/v1/signals")
            .header("cookie", format!("__Host-custom-ui-session={}", person.cookie));
        let request = request.body(Body::empty()).unwrap();
        app_of(state).oneshot(request).await.unwrap().into_body().into_data_stream()
    };
    let (mut alice, mut bob) = (follow("alice").await, follow("bob").await);
    let (run, [test, lint]) = start(&backend.github);
    let passes = [pass(&backend, test).await, pass(&backend, lint).await];
    for number in 0..20 {
        publishes(state, &passes[number % 2], json!({ "a": number })).await;
    }
    // Whatever came within the time that both had, without the other kinds of signals.
    let heard = async |stream: &mut axum::body::BodyDataStream| {
        let mut found = Vec::new();
        while let Ok(Some(part)) = timeout(Duration::from_millis(1200), stream.next()).await {
            let part = part.unwrap();
            let text = std::str::from_utf8(&part).unwrap().trim();
            let signal =
                text.strip_prefix("data: ").map(|data| serde_json::from_str(data).unwrap());
            found.extend(signal.filter(|signal: &Value| signal["type"] == "live_data"));
        }
        found
    };
    let signal =
        json!({ "type": "live_data", "repo": { "owner": "acme", "name": "web" }, "runId": run });
    let signals = heard(&mut alice).await;
    assert!((1..=2).contains(&signals.len()), "{signals:?}");
    assert_eq!(signals[0], signal);
    assert_eq!(heard(&mut bob).await, Vec::<Value>::new());
    // The next update is heard too.
    publishes(state, &passes[0], json!({ "a": "last" })).await;
    assert_eq!(heard(&mut alice).await, [signal]);
}

/// Runs the script of the step, or the command that it installs.
async fn run(script: &str, temp: &Path, url: &str, request_url: &str) -> (i32, String) {
    let action = concat!(env!("CARGO_MANIFEST_DIR"), "/../../actions/live-data");
    let path = format!("{}:{}", temp.join("live-data").display(), std::env::var("PATH").unwrap());
    let child = tokio::process::Command::new("bash")
        .args(["-c", script])
        .env("PATH", path)
        .env("RUNNER_TEMP", temp)
        .env("GITHUB_ACTION_PATH", action)
        .env("GITHUB_PATH", temp.join("path"))
        .env("LIVE_DATA_URL", url)
        .env("ACTIONS_ID_TOKEN_REQUEST_URL", request_url)
        .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "request-token")
        .env("no_proxy", "127.0.0.1")
        .stdin(Stdio::null())
        .output();
    let child = child.await.unwrap();
    let printed = [child.stdout, child.stderr].concat();
    (child.status.code().unwrap(), String::from_utf8(printed).unwrap())
}

async fn the_command_publishes_from_a_job(backend: Backend) {
    let step =
        include_str!("../../../actions/live-data/action.yml").split_once("run: |\n").unwrap().1;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = format!("http://{}", listener.local_addr().unwrap());
    let alice = backend.sign_in("alice").await;
    let (run_id, [test, _]) = start(&backend.github);
    // What the server at this address answers, or none to let the backend answer.
    let trouble = Arc::new(Mutex::new(None::<u16>));
    let (simulator, shown, state) =
        (backend.github.clone(), trouble.clone(), backend.state.clone());
    let tokens = async move |Query(query): Query<HashMap<String, String>>,
                             request: Request<Body>| {
        assert_eq!(request.headers()["authorization"], "Bearer request-token");
        // The backend knows itself by its public address.
        assert!(query["audience"].ends_with("/live-data"));
        axum::Json(json!({ "value": simulator.oidc_token(test, AUDIENCE) }))
    };
    let gate =
        axum::middleware::from_fn(move |request: Request<Body>, next: axum::middleware::Next| {
            let shown = shown.clone();
            async move {
                use axum::response::IntoResponse;
                match *shown.lock().await {
                    Some(status) => StatusCode::from_u16(status).unwrap().into_response(),
                    None => next.run(request).await,
                }
            }
        });
    let router = app(state).layer(gate).route("/token", get(tokens));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let request_url = format!("{here}/token?api-version=2.0");
    let folder = tempfile::tempdir().unwrap();
    let temp = folder.path();
    let command = async |script: &str| run(script, temp, &here, &request_url).await;
    let quiet = (0, String::new());

    let (code, printed) = run(step, temp, &format!("{here}/"), &request_url).await;
    assert_eq!(code, 0, "{printed}");
    let (_, mask) = printed.split_once("::add-mask::").expect(&printed);
    let (secret, rest) = mask.split_once('\n').unwrap();
    assert!(secret.len() > 100 && !rest.contains(secret));
    let on_path = std::fs::read_to_string(temp.join("path")).unwrap();
    assert_eq!(on_path.trim(), temp.join("live-data").to_str().unwrap());

    assert_eq!(command(r#"live-data set tests '{ "passed": 1 }'"#).await, quiet);
    assert_eq!(command(r#"printf '["a",\n"$(b)"]' | live-data set other -"#).await, quiet);
    let value = |name: &str, value: Value| (test, name.to_owned(), value);
    let tests = value("tests", json!({ "passed": 1 }));
    let other = value("other", json!(["a", "$(b)"]));
    assert_eq!(read(&alice, &path(run_id, 1)).await, [other, tests.clone()]);
    assert_eq!(command("live-data remove other").await, quiet);

    // The pass ends, and the command gets another one.
    std::fs::write(temp.join("live-data/pass"), "Authorization: Bearer old\n").unwrap();
    assert_eq!(command("live-data set again 1").await, quiet);
    let again = value("again", json!(1));
    assert_eq!(read(&alice, &path(run_id, 1)).await, [again.clone(), tests.clone()]);

    // A mistake in a value does not stop the job, but a wrong use does.
    let (code, printed) = command("live-data set tests '{'").await;
    assert!(code == 0 && printed.contains("not a JSON object"), "{printed}");
    let (code, printed) = command("live-data set tests ''").await;
    assert!(code == 0 && printed.contains("is empty"), "{printed}");
    for wrong in ["", "set", "set a", "set 'a b' 1", "remove", "other"] {
        assert_eq!(command(&format!("live-data {wrong}")).await.0, 2, "{wrong}");
    }

    assert_eq!(command(r#"printf '"%020000d"' 1 | live-data set tests -"#).await.0, 0);

    // While the server has trouble, the command waits a while before it tries again.
    *trouble.lock().await = Some(503);
    let (code, printed) = command("live-data set tests 2").await;
    assert!(code == 0 && printed.contains("Trying again in 30 seconds"), "{printed}");
    *trouble.lock().await = None;
    assert_eq!(command("live-data set tests 3").await, quiet);
    assert_eq!(read(&alice, &path(run_id, 1)).await, [again.clone(), tests]);
    std::fs::write(temp.join("live-data/paused"), "1").unwrap();
    assert_eq!(command("live-data set tests 4").await, quiet);
    assert_eq!(read(&alice, &path(run_id, 1)).await, [again, value("tests", json!(4))]);

    // Nothing of this stops a job, and the command is there in any case.
    for (url, request_url, warning) in [
        (&*here, "", "::warning::live-data: GitHub gives this job no token"),
        (
            "http://127.0.0.1:1",
            &*request_url,
            "::warning::live-data: There was no usable answer (000)",
        ),
    ] {
        let (code, printed) = run(step, temp, url, request_url).await;
        assert!(code == 0 && printed.contains(warning), "{printed}");
        assert_eq!(command("live-data set tests 5").await, quiet);
    }
    *trouble.lock().await = Some(404);
    // A proxy can answer this while the server starts again, so it is not the end.
    let (code, printed) = run(step, temp, &here, &request_url).await;
    assert!(code == 0 && printed.contains("(404). Trying again in 30 seconds"), "{printed}");
    *trouble.lock().await = None;
    std::fs::write(temp.join("live-data/paused"), "1").unwrap();
    assert_eq!(command("live-data set tests 6").await, quiet);
    assert_eq!(read(&alice, &path(run_id, 1)).await[1].2, json!(6));
    // A server that never takes the pass is not asked all the time.
    *trouble.lock().await = Some(401);
    std::fs::write(temp.join("live-data/pass"), "").unwrap();
    let (code, printed) = command("live-data set tests 7").await;
    assert!(code == 0 && printed.contains("Trying again in 30 seconds"), "{printed}");
    assert_eq!(command("live-data set tests 7").await, quiet);
    *trouble.lock().await = None;
    for url in ["ci.example.com", "http://ci.example.com", "https://ci.example.com/x"] {
        let (code, printed) = run(step, temp, url, &request_url).await;
        assert!(code == 1 && printed.contains("::error::The input url"), "{printed}");
    }
}
