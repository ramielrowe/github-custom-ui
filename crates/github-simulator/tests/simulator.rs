use axum::{Router, body::Bytes, extract::State, http::HeaderMap, routing::post};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::TimeDelta;
use github_simulator::{App, AppInput, Membership, RepoInput, Role, Simulator};
use hmac::{Hmac, KeyInit, Mac};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, jwk::JwkSet};
use reqwest::{Client, Method, Response, StatusCode, redirect::Policy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
};

const CALLBACK: &str = "http://ui.example/auth/callback";
const DEPLOY: &str = ".github/workflows/deploy.yml";
const DEPLOY_FILE: &str = "
name: Deploy
on:
  workflow_dispatch:
    inputs:
      version: { required: true, default: latest }
      region: { type: choice, options: [us, eu] }
      dry: { type: boolean }
      count: { type: number }
jobs:
  build:
    steps: [{ run: make }]
  release:
    environment: production
    steps: [{ name: Ship, run: ./ship.sh }]
";
const CI_FILE: &str = "
on: { push: { branches: [main] } }
jobs: { test: { steps: [{ uses: actions/checkout@v7 }] } }
";

/// One private repo, with alice as writer and bob as reader. Eve has no access.
async fn github() -> Simulator {
    let github = Simulator::start("acme").await;
    for login in ["alice", "bob", "eve"] {
        github.add_user(login);
    }
    let access = [("alice", Role::Write), ("bob", Role::Read)];
    let files = [(DEPLOY, DEPLOY_FILE), (".github/workflows/ci.yml", CI_FILE)];
    github.add_repo("web", RepoInput { private: true, access: &access, files: &files });
    github
}

fn installed_app(github: &Simulator, webhook: &str) -> App {
    let app = github.add_app(AppInput::for_tests(CALLBACK, webhook));
    github.install(app.id, "alice", None);
    app
}

fn client() -> Client {
    Client::builder().user_agent("tests").no_proxy().redirect(Policy::none()).build().unwrap()
}

/// Calls the API as one person.
struct Person {
    github: Simulator,
    token: String,
}

impl Person {
    fn new(github: &Simulator, app: &App, login: &str) -> Self {
        Self { github: github.clone(), token: github.sign_in(app.id, login).access_token }
    }

    async fn call(&self, method: Method, path: &str, body: Value) -> Response {
        let url = format!("{}{path}", self.github.urls().api);
        client().request(method, url).bearer_auth(&self.token).json(&body).send().await.unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        let response = self.call(Method::GET, path, Value::Null).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        response.json().await.unwrap()
    }

    async fn status(&self, method: Method, path: &str, body: Value) -> u16 {
        self.call(method, path, body).await.status().as_u16()
    }
}

#[derive(Clone)]
struct Receiver {
    url: String,
    received: Arc<Mutex<Vec<(HeaderMap, Bytes)>>>,
    answer: Arc<AtomicU16>,
}

impl Receiver {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let receiver = Self {
            url: format!("http://{}/", listener.local_addr().unwrap()),
            received: Arc::default(),
            answer: Arc::new(AtomicU16::new(200)),
        };
        let receive = |State(this): State<Receiver>, headers: HeaderMap, body: Bytes| async move {
            this.received.lock().unwrap().push((headers, body));
            let status = axum::http::StatusCode::from_u16(this.answer.load(Ordering::Relaxed));
            // Only a redirect uses the address.
            (status.unwrap(), [("location", "/")])
        };
        let router = Router::new().route("/", post(receive)).with_state(receiver.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        receiver
    }

    /// Event and action of each webhook.
    fn events(&self) -> Vec<String> {
        let received = self.received.lock().unwrap();
        let event = |(headers, body): &(HeaderMap, Bytes)| {
            let body: Value = serde_json::from_slice(body).unwrap();
            let name = headers["x-github-event"].to_str().unwrap();
            format!("{name}.{}", body["action"].as_str().unwrap())
        };
        received.iter().map(event).collect()
    }
}

fn location(response: &Response) -> (String, HashMap<String, String>) {
    let url = response.headers()["location"].to_str().unwrap().parse::<url::Url>().unwrap();
    let query = url.query_pairs().into_owned().collect();
    (url[..url::Position::AfterPath].to_owned(), query)
}

async fn exchange(github: &Simulator, app: &App, extra: Value) -> Value {
    let mut body = json!({ "client_id": app.client_id, "client_secret": app.client_secret });
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let url = format!("{}/login/oauth/access_token", github.urls().web);
    let response = client().post(url).header("accept", "application/json").json(&body).send().await;
    let response = response.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

async fn authorize(github: &Simulator, app: &App, extra: &[(&str, &str)]) -> Response {
    let url = format!("{}/login/oauth/authorize", github.urls().web);
    let query = [("client_id", app.client_id.as_str()), ("state", "s1")];
    client().get(url).query(&query).query(extra).send().await.unwrap()
}

#[tokio::test]
async fn sign_in_uses_each_code_once_and_checks_pkce() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest("verifier"));
    let query = [
        ("redirect_uri", CALLBACK),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("simulated_user", "alice"),
    ];

    let page = authorize(&github, &app, &query[..3]).await.text().await.unwrap();
    assert!(page.contains("alice") && page.contains("bob"));

    let (to, answer) = location(&authorize(&github, &app, &query).await);
    assert_eq!((to.as_str(), answer["state"].as_str()), (CALLBACK, "s1"));
    let wrong =
        exchange(&github, &app, json!({ "code": answer["code"], "code_verifier": "x" })).await;
    assert_eq!(wrong["error"], "bad_verification_code");

    let (_, answer) = location(&authorize(&github, &app, &query).await);
    let input =
        json!({ "code": answer["code"], "code_verifier": "verifier", "redirect_uri": CALLBACK });
    let tokens = exchange(&github, &app, input.clone()).await;
    assert_eq!(tokens["expires_in"], 28_800);
    let person =
        Person { github: github.clone(), token: tokens["access_token"].as_str().unwrap().into() };
    assert_eq!(person.get("/user").await["login"], "alice");
    assert_eq!(exchange(&github, &app, input).await["error"], "bad_verification_code");
}

#[tokio::test]
async fn sign_in_returns_only_to_registered_addresses() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    for bad in [
        "http://evil.example/auth/callback",
        "http://ui.example/auth/callback-evil",
        "http://ui.example/auth/callback/more",
        "http://ui.example/auth/callback?x=1",
        "nope",
    ] {
        let query = [("redirect_uri", bad), ("simulated_user", "alice")];
        let (to, answer) = location(&authorize(&github, &app, &query).await);
        assert_eq!(
            (to.as_str(), answer["error"].as_str()),
            (CALLBACK, "redirect_uri_mismatch"),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn refreshing_replaces_both_tokens() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let old = github.sign_in(app.id, "alice");
    let input = json!({ "grant_type": "refresh_token", "refresh_token": old.refresh_token });
    let new = exchange(&github, &app, input.clone()).await;

    let old = Person { github: github.clone(), token: old.access_token };
    let new =
        Person { github: github.clone(), token: new["access_token"].as_str().unwrap().into() };
    assert_eq!(old.status(Method::GET, "/user", Value::Null).await, 401);
    assert_eq!(new.status(Method::GET, "/user", Value::Null).await, 200);
    assert_eq!(exchange(&github, &app, input).await["error"], "bad_refresh_token");

    github.advance_time(TimeDelta::hours(8));
    assert_eq!(new.status(Method::GET, "/user", Value::Null).await, 401);
}

#[tokio::test]
async fn people_and_apps_reach_only_what_they_may() {
    let github = github().await;
    let app = github.add_app(AppInput::for_tests(CALLBACK, "http://127.0.0.1:1/"));
    let [alice, bob, eve] = ["alice", "bob", "eve"].map(|login| Person::new(&github, &app, login));
    let dispatch = format!(
        "/repos/acme/web/actions/workflows/{}/dispatches",
        github.workflow_id("web", DEPLOY)
    );
    let main = json!({ "ref": "main" });

    assert_eq!(
        alice.status(Method::GET, "/repos/acme/web", Value::Null).await,
        404,
        "not installed"
    );
    github.install(app.id, "alice", None);
    assert_eq!(alice.get("/repos/acme/web").await["permissions"]["push"], true);
    assert_eq!(bob.get("/repos/acme/web").await["permissions"]["push"], false);
    assert_eq!(eve.status(Method::GET, "/repos/acme/web", Value::Null).await, 404);
    assert_eq!(bob.get("/user/installations").await["total_count"], 1);
    assert_eq!(eve.get("/user/installations").await["total_count"], 0);

    assert_eq!(alice.status(Method::POST, &dispatch, main.clone()).await, 204);
    assert_eq!(bob.status(Method::POST, &dispatch, main.clone()).await, 403);
    assert_eq!(eve.status(Method::POST, &dispatch, main.clone()).await, 404);

    // The same person through an app that asked for nothing.
    let weak = github.add_app(AppInput { name: "Weak".into(), ..AppInput::default() });
    github.install(weak.id, "alice", None);
    let alice = Person::new(&github, &weak, "alice");
    assert_eq!(alice.status(Method::GET, "/repos/acme/web", Value::Null).await, 200);
    assert_eq!(alice.status(Method::GET, "/repos/acme/web/actions/runs", Value::Null).await, 403);
    assert_eq!(alice.status(Method::POST, &dispatch, main).await, 403);
}

#[tokio::test]
async fn dispatch_follows_the_workflow_file() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let path = "/repos/acme/web/actions/workflows/deploy.yml/dispatches";
    for (input, status) in [
        (json!({ "ref": "nope" }), 422),
        (json!({ "ref": github.head("web", "main") }), 422),
        (json!({ "ref": "main", "inputs": { "other": "x" } }), 422),
        (json!({ "ref": "main", "inputs": { "version": "" } }), 422),
        (json!({ "ref": "main", "inputs": { "region": "mars" } }), 422),
        (json!({ "ref": "main", "inputs": { "dry": "maybe" } }), 422),
        (json!({ "ref": "main", "inputs": { "count": "few" } }), 422),
        (json!({ "ref": "main", "inputs": { "region": "eu", "dry": true, "count": 2 } }), 204),
    ] {
        assert_eq!(alice.status(Method::POST, path, input.clone()).await, status, "{input}");
    }

    let names = (0..26).map(|index| format!("i{index}")).collect::<Vec<_>>();
    let known = names.iter().map(|name| format!("{name}: {{}}")).collect::<Vec<_>>().join(", ");
    let file = format!(
        "on: {{ workflow_dispatch: {{ inputs: {{ {known} }} }} }}\njobs: {{ a: {{ steps: [{{ run: a }}] }} }}"
    );
    github.push("web", "main", "alice", "Add", &[(".github/workflows/many.yml", &file)]);
    for (count, status) in [(25, 204), (26, 422)] {
        let inputs: HashMap<_, _> = names[..count].iter().map(|name| (name, "x")).collect();
        let path = "/repos/acme/web/actions/workflows/many.yml/dispatches";
        let input = json!({ "ref": "main", "inputs": inputs });
        assert_eq!(alice.status(Method::POST, path, input).await, status, "{count} inputs");
    }

    let ci = "/repos/acme/web/actions/workflows/ci.yml/dispatches";
    assert_eq!(alice.status(Method::POST, ci, json!({ "ref": "main" })).await, 422);

    let input = json!({ "ref": "main", "return_run_details": true });
    let answer: Value = alice.call(Method::POST, path, input).await.json().await.unwrap();
    let run =
        alice.get(&format!("/repos/acme/web/actions/runs/{}", answer["workflow_run_id"])).await;
    assert_eq!((&run["event"], &run["status"]), (&json!("workflow_dispatch"), &json!("queued")));
    assert_eq!(run["actor"]["login"], "alice");

    let disable = "/repos/acme/web/actions/workflows/deploy.yml/disable";
    assert_eq!(alice.status(Method::PUT, disable, Value::Null).await, 204);
    assert_eq!(alice.status(Method::POST, path, json!({ "ref": "main" })).await, 422);
}

#[tokio::test]
async fn a_run_sends_webhooks_and_records_its_deployment() {
    let github = github().await;
    let receiver = Receiver::start().await;
    let app = installed_app(&github, &receiver.url);
    let alice = Person::new(&github, &app, "alice");
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    github.finish(run);
    github.webhooks_sent().await;
    assert_eq!(
        receiver.events(),
        [
            "installation.created",
            "workflow_run.requested",
            "workflow_job.queued",
            "workflow_job.queued",
            "workflow_run.in_progress",
            "workflow_job.in_progress",
            "workflow_job.completed",
            "deployment.created",
            "deployment_status.created",
            "workflow_job.in_progress",
            "deployment_status.created",
            "workflow_job.completed",
            "workflow_run.completed",
        ]
    );
    let (headers, body) = receiver.received.lock().unwrap().last().unwrap().clone();
    let mut mac = Hmac::<Sha256>::new_from_slice(app.webhook.secret.as_bytes()).unwrap();
    mac.update(&body);
    let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    assert_eq!(headers["x-hub-signature-256"], signature);

    let deployments = alice.get("/repos/acme/web/deployments?environment=production").await;
    let statuses = format!("/repos/acme/web/deployments/{}/statuses", deployments[0]["id"]);
    assert_eq!(alice.get(&statuses).await[0]["state"], "success");

    // The next deployment makes this one inactive, also under another spelling of the name.
    github.add_environment("web", "Production", None);
    github.finish(github.dispatch("web", DEPLOY, "main", "alice"));
    assert_eq!(alice.get(&statuses).await[0]["state"], "inactive");
    github.webhooks_sent().await;
    let received = receiver.received.lock().unwrap();
    assert!(!received.iter().any(|(_, body)| {
        let body: Value = serde_json::from_slice(body).unwrap();
        body["deployment_status"]["state"] == "inactive"
    }));
}

#[tokio::test]
async fn pushes_start_only_the_workflows_that_listen() {
    let github = github().await;
    assert!(github.active_runs().is_empty());
    github.push("web", "topic", "alice", "Try", &[("a.txt", "a")]);
    assert!(github.active_runs().is_empty());
    let sha = github.push("web", "main", "alice", "Ship", &[("a.txt", "a")]);
    let [run] = github.active_runs()[..] else { panic!("one run") };
    assert_eq!((github.run(run).event.as_str(), &github.run(run).sha), ("push", &sha));
    github.finish(run);

    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let disable = "/repos/acme/web/actions/workflows/ci.yml/disable";
    assert_eq!(alice.status(Method::PUT, disable, Value::Null).await, 204);
    github.push("web", "main", "alice", "Ship more", &[("a.txt", "b")]);
    assert!(github.active_runs().is_empty(), "a disabled workflow does not start");
}

#[tokio::test]
async fn logs_appear_when_the_job_ends_and_need_no_token() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let bob = Person::new(&github, &app, "bob");
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    github.advance(run);
    let job = github.run(run).attempts[0].jobs[0].id;
    let path = format!("/repos/acme/web/actions/jobs/{job}/logs");
    assert_eq!(bob.status(Method::GET, &path, Value::Null).await, 404);

    github.finish(run);
    let response = bob.call(Method::GET, &path, Value::Null).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let address = response.headers()["location"].to_str().unwrap();
    let log = client().get(address).send().await.unwrap().text().await.unwrap();
    let (time, first) = log.lines().next().unwrap().split_once(' ').unwrap();
    assert_eq!((time.len(), first), (28, "##[group]Set up job"), "{log}");
    assert!(log.contains("##[group]Run make"), "{log}");
    assert!(!log.contains("##[error]"), "{log}");

    let run = github.dispatch("web", DEPLOY, "main", "alice");
    github.fail(run);
    let job = github.run(run).attempts[0].jobs[0].id;
    let failed = bob
        .call(Method::GET, &format!("/repos/acme/web/actions/jobs/{job}/logs"), Value::Null)
        .await;
    let failed = client().get(failed.headers()["location"].to_str().unwrap()).send().await.unwrap();
    let failed = failed.text().await.unwrap();
    assert!(failed.ends_with(" ##[error]Process completed with exit code 1.\n"), "{failed}");

    github.advance_time(TimeDelta::minutes(2));
    assert_eq!(client().get(address).send().await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn failures_skip_the_rest_and_failed_jobs_can_run_again() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    let path = format!("/repos/acme/web/actions/runs/{run}");
    let outcome = async |query: &str| {
        let jobs = alice.get(&format!("{path}/{query}")).await;
        jobs["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["conclusion"].clone())
            .collect::<Vec<_>>()
    };

    assert_eq!(
        alice.status(Method::POST, &format!("{path}/rerun"), Value::Null).await,
        403,
        "still active"
    );
    while github.run(run).attempts[0].jobs[0].conclusion.is_none() {
        github.advance(run);
    }
    github.fail(run);
    assert_eq!(alice.get(&path).await["conclusion"], "failure");
    assert_eq!(outcome("jobs").await, ["success", "failure"]);

    assert_eq!(
        alice.status(Method::POST, &format!("{path}/rerun-failed-jobs"), Value::Null).await,
        201
    );
    assert_eq!(alice.get(&path).await["run_attempt"], 2);
    assert_eq!(outcome("jobs").await, [json!("success"), Value::Null]);
    github.finish(run);
    assert_eq!(alice.get(&path).await["conclusion"], "success");
    assert_eq!(outcome("attempts/1/jobs").await, ["success", "failure"]);
    assert_eq!(outcome("jobs?filter=all").await.len(), 4);

    assert_eq!(alice.status(Method::POST, &format!("{path}/rerun"), Value::Null).await, 201);
    github.fail(run);
    assert_eq!(outcome("jobs").await, ["failure", "skipped"]);
    assert_eq!(alice.status(Method::POST, &format!("{path}/cancel"), Value::Null).await, 409);
    assert_eq!(alice.status(Method::POST, &format!("{path}/rerun"), Value::Null).await, 201);
    assert_eq!(alice.status(Method::POST, &format!("{path}/cancel"), Value::Null).await, 202);
    assert_eq!(alice.get(&path).await["status"], "queued", "GitHub needs a moment to cancel");
    github.advance(run);
    assert_eq!(alice.get(&path).await["conclusion"], "cancelled");

    // A finished run no longer changes.
    let before = alice.get(&path).await;
    github.advance_time(TimeDelta::minutes(1));
    assert!(!github.advance(run));
    assert_eq!(alice.get(&path).await, before);

    assert_eq!(alice.status(Method::POST, &format!("{path}/rerun"), Value::Null).await, 201);
    assert_eq!(alice.status(Method::POST, &format!("{path}/force-cancel"), Value::Null).await, 202);
    assert_eq!(alice.get(&path).await["conclusion"], "cancelled");
}

#[tokio::test]
async fn a_job_can_run_again_with_the_jobs_after_it() {
    let github = github().await;
    let receiver = Receiver::start().await;
    let app = installed_app(&github, &receiver.url);
    let alice = Person::new(&github, &app, "alice");
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    github.finish(run);
    let [build, release] = [0, 1].map(|index| github.run(run).attempts[0].jobs[index].id);
    let open = |run: u64| {
        let jobs = github.run(run).attempts.last().unwrap().jobs.clone();
        jobs.iter().map(|job| job.conclusion.is_none()).collect::<Vec<_>>()
    };
    let rerun = async |job: u64| {
        let path = format!("/repos/acme/web/actions/jobs/{job}/rerun");
        alice.status(Method::POST, &path, Value::Null).await
    };

    let failed = format!("/repos/acme/web/actions/runs/{run}/rerun-failed-jobs");
    assert_eq!(alice.status(Method::POST, &failed, Value::Null).await, 403, "nothing failed");

    assert_eq!(rerun(release).await, 201);
    assert_eq!(open(run), [false, true]);
    github.finish(run);
    // This ID is from the first attempt.
    assert_eq!(rerun(build).await, 201);
    assert_eq!(open(run), [true, true]);
    github.finish(run);

    github.webhooks_sent().await;
    let requested = |event: &&String| *event == "workflow_run.requested";
    assert_eq!(receiver.events().iter().filter(requested).count(), 1);

    github.advance_time(TimeDelta::days(31));
    let alice = Person::new(&github, &app, "alice");
    let path = format!("/repos/acme/web/actions/runs/{run}/rerun");
    assert_eq!(alice.status(Method::POST, &path, Value::Null).await, 403, "too old");
}

#[tokio::test]
async fn an_old_failure_counts_but_does_not_stop_a_picked_job() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    github.fail(run);
    let release = github.run(run).attempts[0].jobs[1].id;
    let path = format!("/repos/acme/web/actions/jobs/{release}/rerun");
    assert_eq!(alice.status(Method::POST, &path, Value::Null).await, 201);
    github.finish(run);
    let run_path = format!("/repos/acme/web/actions/runs/{run}");
    let jobs = alice.get(&format!("{run_path}/jobs")).await;
    assert_eq!(jobs["jobs"][0]["conclusion"], "failure");
    assert_eq!(jobs["jobs"][1]["conclusion"], "success");
    assert_eq!(alice.get(&run_path).await["conclusion"], "failure");
}

#[tokio::test]
async fn jobs_run_in_the_order_of_the_file() {
    let github = github().await;
    let file = "
on: workflow_dispatch
jobs:
  zebra: { steps: [{ run: a }] }
  apple: { steps: [{ run: b }] }
";
    let path = ".github/workflows/order.yml";
    github.push("web", "main", "alice", "Add", &[(path, file)]);
    let run = github.dispatch("web", path, "main", "alice");
    let jobs = github.run(run).attempts[0].jobs.clone();
    assert_eq!(jobs.iter().map(|job| job.name.as_str()).collect::<Vec<_>>(), ["zebra", "apple"]);
}

#[tokio::test]
async fn an_environment_refuses_other_branches() {
    let github = github().await;
    // The second one replaces the first, because GitHub ignores case here.
    github.add_environment("web", "Production", None);
    github.add_environment("web", "production", Some(&["main"]));
    github.push("web", "topic", "alice", "Try", &[]);
    let run = github.dispatch("web", DEPLOY, "topic", "alice");
    github.finish(run);
    let run = github.run(run);
    let release = &run.attempts[0].jobs[1];
    assert_eq!(format!("{:?}", release.conclusion), "Some(Failure)");
    assert!(release.steps.is_empty() && release.deployment.is_none());
}

#[tokio::test]
async fn lists_link_to_their_other_pages() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    for _ in 0..3 {
        github.finish(github.dispatch("web", DEPLOY, "main", "alice"));
    }
    let path = "/repos/acme/web/actions/runs?per_page=2&status=success";
    let response = alice.call(Method::GET, path, Value::Null).await;
    let link = response.headers()["link"].to_str().unwrap().to_owned();
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        (&body["total_count"], body["workflow_runs"].as_array().unwrap().len()),
        (&json!(3), 2)
    );

    let next = link.split(['<', '>']).nth(1).unwrap();
    assert!(link.contains("rel=\"next\"") && next.contains("status=success"), "{link}");
    let response = client().get(next).bearer_auth(&alice.token).send().await.unwrap();
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["workflow_runs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn unchanged_answers_are_free_and_the_limit_resets() {
    let github = github().await;
    github.set_rate_limit(2);
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let url = format!("{}/repos/acme/web", github.urls().api);
    let first = alice.call(Method::GET, "/repos/acme/web", Value::Null).await;
    assert_eq!(first.headers()["x-ratelimit-remaining"], "1");
    let tag = first.headers()["etag"].clone();
    for _ in 0..3 {
        let request = client().get(&url).bearer_auth(&alice.token).header("if-none-match", &tag);
        assert_eq!(request.send().await.unwrap().status(), StatusCode::NOT_MODIFIED);
    }
    assert_eq!(alice.status(Method::GET, "/user", Value::Null).await, 200);
    let refused = alice.call(Method::GET, "/user", Value::Null).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(refused.headers()["x-ratelimit-remaining"], "0");

    let bob = Person::new(&github, &app, "bob");
    assert_eq!(
        bob.status(Method::GET, "/user", Value::Null).await,
        200,
        "each person has their own limit"
    );
    github.advance_time(TimeDelta::hours(1));
    assert_eq!(alice.status(Method::GET, "/user", Value::Null).await, 200);
}

fn app_token(github: &Simulator, app: &App, lifetime: i64) -> String {
    let now = github.now().timestamp();
    let claims = json!({ "iss": app.client_id, "iat": now - 60, "exp": now + lifetime });
    let key = EncodingKey::from_rsa_pem(app.private_key_pem().as_bytes()).unwrap();
    jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &key).unwrap()
}

#[tokio::test]
async fn missed_webhooks_can_be_found_and_sent_again() {
    let github = github().await;
    let receiver = Receiver::start().await;
    let app = installed_app(&github, &receiver.url);
    github.webhooks_sent().await;
    receiver.answer.store(503, Ordering::Relaxed);
    github.revoke_authorization(app.id, "alice");
    github.webhooks_sent().await;
    receiver.answer.store(200, Ordering::Relaxed);

    let person = Person { github: github.clone(), token: app_token(&github, &app, 540) };
    let text =
        person.call(Method::GET, "/app/hook/deliveries", Value::Null).await.text().await.unwrap();
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(list[0]["event"], "github_app_authorization");
    assert_eq!((&list[0]["status_code"], &list[1]["status_code"]), (&json!(503), &json!(200)));
    // A client that reads IDs as floating point numbers would ask for the wrong delivery.
    let id = list[0]["id"].as_u64().unwrap();
    assert!(id > 1 << 53);

    let path = format!("/app/hook/deliveries/{id}/attempts");
    assert_eq!(person.status(Method::POST, &path, Value::Null).await, 202);
    github.webhooks_sent().await;
    let deliveries = github.deliveries();
    let [.., missed, again] = &deliveries[..] else { panic!("two deliveries") };
    assert_eq!((&missed.guid, &missed.payload), (&again.guid, &again.payload));
    assert!(again.redelivery && again.status_code == 200);

    let page = person.call(Method::GET, "/app/hook/deliveries?per_page=1", Value::Null).await;
    let next =
        page.headers()["link"].to_str().unwrap().split(['<', '>']).nth(1).unwrap().to_owned();
    let next: Value =
        client().get(next).bearer_auth(&person.token).send().await.unwrap().json().await.unwrap();
    assert_eq!(next[0]["id"], id);

    github.advance_time(TimeDelta::days(3));
    let person = Person { github: github.clone(), token: app_token(&github, &app, 540) };
    assert_eq!(person.get("/app/hook/deliveries").await, json!([]));
}

#[tokio::test]
async fn app_tokens_are_checked() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let other = github.add_app(AppInput { name: "Other".into(), ..AppInput::default() });
    let status = async |token: String| {
        Person { github: github.clone(), token }.status(Method::GET, "/app", Value::Null).await
    };
    assert_eq!(status(app_token(&github, &app, 540)).await, 200);
    assert_eq!(status(app_token(&github, &app, 3600)).await, 401, "too long");
    assert_eq!(status(app_token(&github, &app, -1)).await, 401, "expired");
    let mut forged = other;
    forged.client_id = app.client_id.clone();
    assert_eq!(status(app_token(&github, &forged, 540)).await, 401, "another key");
    assert_eq!(status(github.sign_in(app.id, "alice").access_token).await, 401, "a person's token");
}

#[tokio::test]
async fn a_manifest_registers_an_app_and_gives_its_credentials_once() {
    let github = github().await;
    let urls = github.urls();
    let manifest = json!({
        "name": "My UI",
        "url": "http://ui.example",
        "redirect_url": "http://ui.example/created",
        "setup_url": "http://ui.example/installed",
        "hook_attributes": { "url": "http://127.0.0.1:1/" },
        "default_permissions": { "actions": "write" },
        "default_events": ["workflow_run"],
    });
    let form = client()
        .post(format!("{}/organizations/acme/settings/apps/new?state=s2", urls.web))
        .form(&[("manifest", manifest.to_string())]);
    let (to, answer) = location(&form.send().await.unwrap());
    assert_eq!((to.as_str(), answer["state"].as_str()), ("http://ui.example/created", "s2"));

    let url = format!("{}/app-manifests/{}/conversions", urls.api, answer["code"]);
    let created = client().post(&url).header("content-length", 0).send().await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created: Value = created.json().await.unwrap();
    for field in ["id", "slug", "client_id", "client_secret", "webhook_secret", "pem"] {
        assert!(!created[field].is_null(), "{field}");
    }
    assert_eq!(
        client().post(&url).header("content-length", 0).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let install =
        client().get(format!("{}/apps/my-ui/installations/new", urls.web)).send().await.unwrap();
    assert_eq!(location(&install).0, "http://ui.example/installed");
}

#[tokio::test]
async fn signing_out_ends_the_token() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let [first, second] = [(); 2].map(|()| Person::new(&github, &app, "alice"));
    let end = async |what: &str, secret: &str, token: &str| {
        let url = format!("{}/applications/{}/{what}", github.urls().api, app.client_id);
        let request = client().delete(url).basic_auth(&app.client_id, Some(secret));
        request.json(&json!({ "access_token": token })).send().await.unwrap().status().as_u16()
    };
    assert_eq!(end("token", "wrong", &first.token).await, 404);
    assert_eq!(end("token", &app.client_secret, &first.token).await, 204);
    assert_eq!(first.status(Method::GET, "/user", Value::Null).await, 401);
    assert_eq!(second.status(Method::GET, "/user", Value::Null).await, 200);
    assert_eq!(end("grant", &app.client_secret, &second.token).await, 204);
    assert_eq!(second.status(Method::GET, "/user", Value::Null).await, 401);
}

#[tokio::test]
async fn a_running_job_can_prove_which_run_it_is() {
    let github = github().await;
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    while github.run(run).attempts[0].jobs[0].conclusion.is_none() {
        github.advance(run);
    }
    github.advance(run);
    let user_repo = github.sign_in(installed_app(&github, "http://127.0.0.1:1/").id, "alice");
    let alice = Person { github: github.clone(), token: user_repo.access_token };
    let repo = alice.get("/repos/acme/web").await;
    let job = github.run(run).attempts[0].jobs[1].id;
    let token = github.oidc_token(job, "https://ui.example");

    let url = format!("{}/.well-known/jwks", github.urls().oidc);
    let keys: JwkSet = client().get(url).send().await.unwrap().json().await.unwrap();
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&["https://ui.example"]);
    validation.set_issuer(&[github.urls().oidc]);
    let key = DecodingKey::from_jwk(&keys.keys[0]).unwrap();
    let claims = jsonwebtoken::decode::<Value>(&token, &key, &validation).unwrap().claims;
    assert_eq!(claims["repository"], "acme/web");
    assert_eq!(claims["environment"], "production");
    let ids = (&repo["owner"]["id"], &repo["id"]);
    let subject = format!("repo:acme@{}/web@{}:environment:production", ids.0, ids.1);
    assert_eq!(claims["sub"], subject);
    assert_eq!(claims["check_run_id"], job.to_string());
    assert_eq!(claims["job_workflow_ref"], claims["workflow_ref"]);
    assert_eq!(claims["job_workflow_sha"], github.head("web", "main"));
    assert_eq!(claims["run_id"], run.to_string());
    assert_eq!(claims["run_attempt"], "1");
    assert_eq!(claims["workflow_ref"], format!("acme/web/{DEPLOY}@refs/heads/main"));
}

#[tokio::test]
async fn team_membership_and_files_can_be_read() {
    let github = github().await;
    github.set_team("approvers", &["alice"]);
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let bob = Person::new(&github, &app, "bob");
    let team = "/orgs/acme/teams/approvers/memberships";
    assert_eq!(bob.get(&format!("{team}/alice")).await["state"], "active");
    assert_eq!(bob.status(Method::GET, &format!("{team}/bob"), Value::Null).await, 404);

    assert_eq!(bob.get("/orgs/ACME/teams/Approvers/memberships/Alice").await["state"], "active");
    github.invite_to_team("approvers", "eve");
    assert_eq!(bob.get(&format!("{team}/eve")).await["state"], "pending");

    let folder = "/repos/acme/web/contents/.github/workflows";
    let list = bob.get(folder).await;
    let entry = list.as_array().unwrap().iter().find(|entry| entry["path"] == DEPLOY).unwrap();
    assert_eq!((&entry["name"], &entry["type"]), (&json!("deploy.yml"), &json!("file")));
    let blob = format!("/repos/acme/web/git/blobs/{}", entry["sha"].as_str().unwrap());
    let blob = bob.get(&blob).await["content"].as_str().unwrap().replace('\n', "");
    let text = base64::engine::general_purpose::STANDARD.decode(blob).unwrap();
    assert_eq!(text, DEPLOY_FILE.as_bytes());
    let file = bob.get(&format!("/repos/acme/web/contents/{DEPLOY}?ref=main")).await;
    let content = file["content"].as_str().unwrap().replace('\n', "");
    let text = base64::engine::general_purpose::STANDARD.decode(content).unwrap();
    assert_eq!(text, DEPLOY_FILE.as_bytes());

    github.uninstall(app.id, "alice");
    assert_eq!(bob.status(Method::GET, &format!("{team}/alice"), Value::Null).await, 403);
}

#[tokio::test]
async fn branches_can_be_compared_and_have_rules() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let bob = Person::new(&github, &app, "bob");
    let first = github.head("web", "main");
    let other = github.push("web", "other", "alice", "Other", &[("a", "1")]);
    let second = github.push("web", "main", "alice", "Second", &[("b", "2")]);

    let web = "/repos/acme/web";
    let status = async |base: &str| {
        let path = format!("{web}/compare/{base}...main?per_page=1&page=2");
        bob.get(&path).await["status"].as_str().unwrap().to_owned()
    };
    assert_eq!(status(&first).await, "ahead");
    assert_eq!(status(&second).await, "identical");
    assert_eq!(status(&other).await, "diverged");
    let back = bob.get(&format!("{web}/compare/{second}...{first}")).await;
    assert_eq!(back["status"], "behind");
    let id = bob.get(web).await["id"].clone();
    assert_eq!(bob.get(&format!("/repositories/{id}")).await["name"], "web");
    let unknown = format!("{web}/compare/{}...main?per_page=1&page=2", "a".repeat(40));
    assert_eq!(bob.status(Method::GET, &unknown, Value::Null).await, 404);

    let branch = bob.get(&format!("{web}/branches/main")).await;
    assert_eq!((&branch["commit"]["sha"], &branch["protected"]), (&json!(second), &json!(false)));
    assert_eq!(bob.get(&format!("{web}/rules/branches/main")).await, json!([]));
    github.protect("web", 2);
    assert_eq!(bob.get(&format!("{web}/branches/main")).await["protected"], true);
    let rules = bob.get(&format!("{web}/rules/branches/main")).await;
    assert_eq!(rules[0]["parameters"]["required_approving_review_count"], 2);

    github.add_environment("web", "production", Some(&["main"]));
    let policies = format!("{web}/environments/production/deployment-branch-policies");
    assert_eq!(bob.get(&policies).await["branch_policies"][0]["name"], "main");
}

#[tokio::test]
async fn people_can_read_their_own_membership() {
    let github = github().await;
    github.set_team("approvers", &["bob"]);
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let bob = Person::new(&github, &app, "bob");
    let own = "/user/memberships/orgs/acme";
    let membership = bob.get(own).await;
    assert_eq!(membership["state"], "active");
    assert_eq!(membership["user"]["login"], "bob");
    assert_eq!(membership["organization"]["login"], "acme");
    let other = "/user/memberships/orgs/other";
    assert_eq!(bob.status(Method::GET, other, Value::Null).await, 404);

    github.set_membership("bob", Membership::Invited);
    assert_eq!(bob.get(own).await["state"], "pending");
    github.set_membership("bob", Membership::None);
    assert_eq!(bob.status(Method::GET, own, Value::Null).await, 404);
    // Someone who leaves the organization leaves its teams too.
    let alice = Person::new(&github, &app, "alice");
    let team = "/orgs/acme/teams/approvers/memberships/bob";
    assert_eq!(alice.status(Method::GET, team, Value::Null).await, 404);

    github.uninstall(app.id, "alice");
    assert_eq!(alice.status(Method::GET, own, Value::Null).await, 403);
}

#[tokio::test]
async fn unsupported_requests_are_easy_to_notice() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    for path in ["/repos/acme/web/pulls", "/repos/acme/web/actions/runs?created=2026-01-01"] {
        assert_eq!(alice.status(Method::GET, path, Value::Null).await, 501, "{path}");
    }
}

#[tokio::test]
async fn requests_need_a_user_agent_and_a_known_version() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let token = github.sign_in(app.id, "alice").access_token;
    let url = format!("{}/user", github.urls().api);
    let anonymous = Client::builder().no_proxy().build().unwrap();
    let response = anonymous.get(&url).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    for (version, status) in [("2022-11-28", 200), ("2026-03-10", 200), ("2020-01-01", 400)] {
        let request = client().get(&url).bearer_auth(&token);
        let response = request.header("x-github-api-version", version).send().await.unwrap();
        assert_eq!(response.status().as_u16(), status, "{version}");
    }
}

#[tokio::test]
async fn names_ignore_case_and_pages_can_be_far_away() {
    let github = github().await;
    let app = installed_app(&github, "http://127.0.0.1:1/");
    let alice = Person::new(&github, &app, "alice");
    let dispatch = "/repos/Acme/WEB/actions/workflows/deploy.yml/dispatches";
    assert_eq!(alice.status(Method::POST, dispatch, json!({ "ref": "main" })).await, 204);
    github.finish(github.active_runs()[0]);
    let found = alice.get("/repos/ACME/Web/deployments?environment=Production").await;
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(alice.get("/repos/acme/web").await["name"], "web");
    let far = format!("/repos/acme/web/actions/runs?page={}", u64::MAX);
    assert_eq!(alice.get(&far).await["workflow_runs"], json!([]));
}

#[tokio::test]
async fn events_need_their_permission() {
    let github = github().await;
    let receiver = Receiver::start().await;
    let mut input = AppInput::for_tests(CALLBACK, &receiver.url);
    input.default_permissions.remove("deployments");
    let app = github.add_app(input);
    github.install(app.id, "alice", None);
    github.finish(github.dispatch("web", DEPLOY, "main", "alice"));
    github.webhooks_sent().await;
    let events = receiver.events();
    assert!(events.iter().any(|event| event == "workflow_run.completed"));
    assert!(!events.iter().any(|event| event.starts_with("deployment")), "{events:?}");

    let manifest = json!({
        "name": "Bad",
        "url": "http://ui.example",
        "redirect_url": "http://ui.example/created",
        "default_permissions": { "actions": "read" },
        "default_events": ["deployment"],
    });
    let url = format!("{}/organizations/acme/settings/apps/new?state=s", github.urls().web);
    let form = client().post(url).form(&[("manifest", manifest.to_string())]);
    assert_eq!(form.send().await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn webhooks_do_not_follow_redirects() {
    let github = github().await;
    let receiver = Receiver::start().await;
    receiver.answer.store(307, Ordering::Relaxed);
    installed_app(&github, &receiver.url);
    github.webhooks_sent().await;
    assert_eq!(receiver.events().len(), 1);
    assert_eq!(github.deliveries()[0].status_code, 307);
}

#[tokio::test]
async fn apps_and_sign_ins_survive_a_restart() {
    let before = github().await;
    let app = installed_app(&before, "http://127.0.0.1:1/");
    let token = before.sign_in(app.id, "alice").access_token;

    let after = github().await;
    after.restore_apps(&before.save_apps()).unwrap();
    let alice = Person { github: after.clone(), token };
    assert_eq!(alice.get("/user/installations").await["total_count"], 1);
    let tokens = after.sign_in(app.id, "bob");
    let bob = Person { github: after.clone(), token: tokens.access_token };
    assert_eq!(bob.get("/user").await["login"], "bob");
    let jwt = app_token(&after, &app, 60);
    let url = format!("{}/app", after.urls().api);
    let response = client().get(url).bearer_auth(jwt).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_ne!(after.add_app(AppInput::for_tests(CALLBACK, "http://127.0.0.1:1/")).id, app.id);

    // The backend remembers runs, so a later simulator must not use their IDs again.
    let run = before.dispatch("web", DEPLOY, "main", "bob");
    let third = github().await;
    third.restore_apps(&before.save_apps()).unwrap();
    assert!(third.dispatch("web", DEPLOY, "main", "bob") > run);
}
