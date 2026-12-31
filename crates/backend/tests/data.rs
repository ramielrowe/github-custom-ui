//! Reads and changes things through the API like a page does, against the simulated GitHub.

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use backend::{
    AppState,
    api::session::ActionName,
    app,
    config::Settings,
    github::GitHubUrls,
    github_app::{GitHubApp, Registration},
    sessions::{self, Account},
};
use chrono::TimeDelta;
use github_simulator::{AppInput, RepoInput, Role, Simulator};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use url::Url;

const CI: &str = ".github/workflows/ci.yml";
const CI_FILE: &str = "
name: CI
on: { push: { branches: [main] } }
jobs: { test: { steps: [{ run: make test }] } }
";
const DEPLOY: &str = ".github/workflows/deploy.yml";
const DEPLOY_FILE: &str = "
name: Deploy
on:
  workflow_dispatch:
    inputs:
      version: { description: What to deploy, required: true, default: latest }
      region: { type: choice, options: [us, eu], default: us }
      dry: { type: boolean }
      count: { type: number }
jobs:
  build:
    steps: [{ run: make }]
  release:
    environment: production
    steps: [{ name: Ship, run: ./ship.sh }]
";

struct Backend {
    github: Simulator,
    state: AppState,
    app_id: u64,
}

fn settings(github: GitHubUrls, disabled_actions: Vec<ActionName>) -> Settings {
    Settings {
        public_url: "https://ci.example.com".parse().unwrap(),
        webhook_url: None,
        organization: "acme".to_owned().try_into().unwrap(),
        team: None,
        encryption_key: [1; 32],
        github,
        frontend: None,
        disabled_actions,
    }
}

/// A backend for one private repo. Alice can write to it, Bob can read it, and Eve does not see it.
async fn backend(database: &PgPool, disabled_actions: Vec<ActionName>) -> Backend {
    let github = Simulator::start("acme").await;
    for login in ["alice", "bob", "eve"] {
        github.add_user(login);
    }
    let access = [("alice", Role::Write), ("bob", Role::Read)];
    let files = [(CI, CI_FILE), (DEPLOY, DEPLOY_FILE), ("docs/a b.md", "Read me\n")];
    github.add_repo("web", RepoInput { private: true, access: &access, files: &files });

    let url = Url::parse(&github.urls().web).unwrap();
    let settings = settings(GitHubUrls::simulated(&url, &url), disabled_actions);
    let state = AppState::new(database.clone(), settings);
    let app = github.add_app(AppInput::for_tests("https://ci.example.com/", "http://127.0.0.1:1/"));
    github.install(app.id, "alice", None);
    let registration = json!({
        "id": app.id, "slug": app.slug, "client_id": app.client_id,
        "client_secret": app.client_secret, "pem": app.private_key_pem(),
        "webhook_secret": null, "owner": { "id": 1, "login": "acme" },
    });
    let registration: Registration = serde_json::from_value(registration).unwrap();
    assert!(GitHubApp::save(&state, &registration).await.unwrap());
    Backend { github, state, app_id: app.id }
}

impl Backend {
    async fn sign_in(&self, login: &str) -> Person {
        let tokens = self.github.sign_in(self.app_id, login);
        let tokens = json!({ "access_token": tokens.access_token, "expires_in": 28800,
            "refresh_token": tokens.refresh_token });
        let user = reqwest::Client::builder().user_agent("tests").no_proxy().build().unwrap();
        let user = user.get(format!("{}/user", self.github.urls().api));
        let user = user.bearer_auth(tokens["access_token"].as_str().unwrap());
        let account: Account = user.send().await.unwrap().json().await.unwrap();
        let id = account.id;
        let app = GitHubApp::load(&self.state).await.unwrap().unwrap();
        let tokens = serde_json::from_value(tokens).unwrap();
        let cookie = sessions::create(&self.state, &app, account, tokens).await.unwrap();
        Person { app: app_of(&self.state), cookie, id }
    }
}

fn app_of(state: &AppState) -> Router {
    app(state.clone())
}

struct Person {
    app: Router,
    cookie: String,
    id: u64,
}

impl Person {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("cookie", format!("__Host-custom-ui-session={}", self.cookie))
            .header("x-custom-ui", "1")
            .header("x-custom-ui-person", self.id)
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())));
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("ghu_"), "a browser got a token");
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.send("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    /// For answers that are not JSON.
    async fn text(&self, path: &str) -> (HeaderMap, String) {
        let request = Request::builder()
            .uri(format!("/api/v1{path}"))
            .header("cookie", format!("__Host-custom-ui-session={}", self.cookie));
        let response = self.app.clone().oneshot(request.body(Body::empty()).unwrap()).await;
        let (parts, body) = response.unwrap().into_parts();
        assert_eq!(parts.status, StatusCode::OK, "{path}");
        let body = to_bytes(body, usize::MAX).await.unwrap();
        (parts.headers, String::from_utf8(body.into()).unwrap())
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.send("POST", path, Some(body)).await;
        assert!(status.is_success(), "{path}: {status} {answer}");
        answer
    }

    /// The code of the error.
    async fn refused(&self, method: &str, path: &str, body: Option<Value>) -> String {
        let (status, body) = self.send(method, path, body).await;
        assert!(!status.is_success(), "{path}: {body}");
        body["error"]["code"].as_str().unwrap_or_else(|| panic!("{path}: {status}")).to_owned()
    }

    /// Follows the cursor to the end, and gives one field of every item.
    async fn all(&self, path: &str, field: &str) -> Vec<Value> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let separator = if path.contains('?') { '&' } else { '?' };
            let page = self.get(&format!("{path}{separator}cursor={cursor}")).await;
            found.extend(page["items"].as_array().unwrap().iter().map(|item| item[field].clone()));
            match page["nextCursor"].as_str() {
                Some(next) => cursor = next.to_owned(),
                None => return found,
            }
        }
    }
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn people_see_the_repos_that_github_lets_them_see(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let (alice, bob, eve) = (
        backend.sign_in("alice").await,
        backend.sign_in("bob").await,
        backend.sign_in("eve").await,
    );

    let repos = alice.get("/repos").await;
    let web = &repos["items"][0];
    assert_eq!(repos["nextCursor"], Value::Null);
    assert_eq!(
        *web,
        json!({
            "owner": "acme", "name": "web", "id": web["id"], "private": true, "archived": false,
            "defaultBranch": "main", "access": "write",
            "url": format!("{}/acme/web", backend.github.urls().web),
        })
    );
    assert_eq!(alice.get("/repos/acme/web").await, *web);
    assert_eq!(bob.get("/repos/acme/web").await["access"], "read");

    assert_eq!(eve.get("/repos").await, json!({ "items": [], "nextCursor": null }));
    let run = backend.github.dispatch("web", DEPLOY, "main", "alice");
    backend.github.finish(run);
    let job = backend.github.run(run).latest().jobs[0].id;
    let artifact = backend.github.add_artifact(run, "data", &[("a.json", "{}")]);
    let workflow = backend.github.workflow_id("web", DEPLOY);
    for path in [
        "/repos/acme/web".to_owned(),
        "/repos/acme/web/workflows".into(),
        format!("/repos/acme/web/workflows/{workflow}/form"),
        "/repos/acme/web/runs".into(),
        format!("/repos/acme/web/runs/{run}"),
        format!("/repos/acme/web/runs/{run}/jobs"),
        format!("/repos/acme/web/runs/{run}/artifacts"),
        format!("/repos/acme/web/jobs/{job}/log"),
        format!("/repos/acme/web/artifacts/{artifact}/files"),
        format!("/repos/acme/web/artifacts/{artifact}/file?path=a.json"),
        "/repos/acme/web/environments".into(),
        "/repos/acme/web/deployments".into(),
        "/github?path=/repos/acme/web".into(),
        "/github?path=/repos/acme/web/environments".into(),
    ] {
        alice.get(&path).await;
        assert_eq!(eve.refused("GET", &path, None).await, "not_found", "{path}");
        // Someone could otherwise use this deployment for any public repo.
        let elsewhere = path.replace("/acme/", "/other/");
        let code = alice.refused("GET", &elsewhere, None).await;
        assert!(["not_found", "invalid_request"].contains(&&*code), "{elsewhere}: {code}");
    }
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn repos_can_be_searched_across_pages(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    for number in 0..120 {
        let name = format!("{}-{number:03}", if number % 50 == 49 { "Rare" } else { "service" });
        let access = [("alice", Role::Read)];
        backend.github.add_repo(&name, RepoInput { private: true, access: &access, files: &[] });
    }
    let alice = backend.sign_in("alice").await;
    assert_eq!(alice.all("/repos", "name").await.len(), 121);
    assert_eq!(alice.all("/repos?search=rARE", "name").await, ["Rare-049", "Rare-099"]);
    assert_eq!(alice.all("/repos?search=service", "name").await.len(), 118);
    assert_eq!(alice.all("/repos?search=nothing", "name").await, [""; 0]);
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn runs_jobs_logs_and_artifacts(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    let repo = "/repos/acme/web";

    let id = github.dispatch("web", DEPLOY, "main", "bob");
    let sha = github.head("web", "main");
    let run = alice.get(&format!("{repo}/runs/{id}")).await;
    assert_eq!(
        run,
        json!({
            "id": id, "repo": { "owner": "acme", "name": "web" },
            "workflowId": github.workflow_id("web", DEPLOY), "workflowName": "Deploy",
            "title": "Deploy", "number": 1, "attempt": 1, "event": "workflow_dispatch",
            "branch": "main", "sha": sha, "state": "queued", "conclusion": null,
            "createdAt": run["createdAt"], "startedAt": run["startedAt"], "completedAt": null,
            "startedBy": run["startedBy"], "attemptStartedBy": run["startedBy"],
            "url": format!("{}/acme/web/actions/runs/{id}", github.urls().web),
        })
    );
    assert_eq!(run["startedBy"]["login"], "bob");

    // The first job runs, and the second one waits.
    github.advance(id);
    let jobs = alice.get(&format!("{repo}/runs/{id}/jobs")).await;
    let (build, release) = (&jobs["items"][0], &jobs["items"][1]);
    assert_eq!((&build["state"], &build["conclusion"]), (&json!("running"), &Value::Null));
    assert_eq!(build["runnerName"], "Simulated runner");
    assert_eq!(build["steps"][0]["name"], "Set up job");
    assert_eq!(build["steps"][0]["state"], "running");
    assert_eq!(build["steps"][1]["state"], "queued");
    assert!(build["startedAt"].is_string());
    assert_eq!((&release["state"], &release["startedAt"]), (&json!("queued"), &Value::Null));
    let log = |job: &Value| format!("{repo}/jobs/{}/log", job["id"]);
    assert_eq!(alice.get(&log(build)).await, json!({ "status": "not_finished" }));

    github.fail(id);
    let run = alice.get(&format!("{repo}/runs/{id}")).await;
    assert_eq!((&run["state"], &run["conclusion"]), (&json!("completed"), &json!("failure")));
    assert!(run["completedAt"].is_string());
    let text = alice.get(&log(build)).await;
    assert_eq!((&text["status"], &text["truncated"]), (&json!("available"), &json!(false)));
    assert!(text["text"].as_str().unwrap().contains("Set up job"));
    assert_eq!(alice.get(&log(release)).await, json!({ "status": "never_ran" }));
    // GitHub can need a moment to save a log, so a missing one is not expired at once.
    github.delete_logs(id);
    assert_eq!(alice.get(&log(build)).await, json!({ "status": "not_finished" }));

    let artifacts = format!("{repo}/runs/{id}/artifacts");
    let report = github.add_file_artifact(id, "report", b"twelve bytes");
    let artifact = alice.get(&artifacts).await["items"][0].clone();
    assert_eq!((&artifact["name"], &artifact["sizeBytes"]), (&json!("report"), &json!(12)));
    assert_eq!((&artifact["id"], &artifact["expired"]), (&json!(report), &json!(false)));
    let url = format!("{}/artifacts/{}", run["url"].as_str().unwrap(), artifact["id"]);
    assert_eq!(artifact["url"], url);

    // Attempts are kept apart.
    alice.post(&format!("{repo}/runs/{id}/rerun"), json!({ "jobs": "all" })).await;
    let run = alice.get(&format!("{repo}/runs/{id}")).await;
    assert_eq!((&run["attempt"], &run["state"]), (&json!(2), &json!("queued")));
    assert_eq!(run["startedBy"]["login"], "bob");
    assert_eq!(run["attemptStartedBy"]["login"], "alice");
    assert_eq!(
        alice
            .refused("POST", &format!("{repo}/runs/{id}/rerun"), Some(json!({ "jobs": "all" })))
            .await,
        "conflict"
    );
    let first = alice.get(&format!("{repo}/runs/{id}?attempt=1")).await;
    assert_eq!((&first["attempt"], &first["conclusion"]), (&json!(1), &json!("failure")));
    let jobs = alice.get(&format!("{repo}/runs/{id}/jobs?attempt=1")).await;
    assert_eq!(jobs["items"][0]["id"], build["id"]);
    let jobs = alice.get(&format!("{repo}/runs/{id}/jobs")).await;
    assert_ne!(jobs["items"][0]["id"], build["id"]);
    assert_eq!(
        alice.refused("GET", &format!("{repo}/runs/{id}?attempt=9"), None).await,
        "not_found"
    );
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn files_in_artifacts_can_be_read(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    let files = |id: u64| format!("/repos/acme/web/artifacts/{id}/files");
    let file = |id: u64, path: &str| format!("/repos/acme/web/artifacts/{id}/file?path={path}");

    // An archive works while the run is still going.
    let content = [("summary.json", r#"{"passed":3}"#), ("details/a b.txt", "\u{feff}héllo")];
    let results = github.add_artifact(run, "results", &content);
    assert_eq!(
        alice.get(&files(results)).await,
        json!({ "truncated": false, "files": [
            { "path": "summary.json", "sizeBytes": 12 },
            { "path": "details/a b.txt", "sizeBytes": 9 },
        ] })
    );
    assert_eq!(alice.get(&file(results, "summary.json")).await, json!({ "passed": 3 }));
    let (headers, text) = alice.text(&file(results, "details/a%20b.txt")).await;
    assert_eq!(text, "héllo");
    assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["content-security-policy"], "sandbox");
    assert_eq!(headers["cache-control"], "no-store");

    // A single file, uploaded as it is, counts as an artifact with one file.
    let page = github.add_file_artifact(run, "page.html", b"<script>alert(1)</script>");
    let listed = json!({ "files": [{ "path": "page.html", "sizeBytes": 25 }], "truncated": false });
    assert_eq!(alice.get(&files(page)).await, listed);
    let (headers, text) = alice.text(&file(page, "page.html")).await;
    assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    assert_eq!(text, "<script>alert(1)</script>");
    let empty = github.add_file_artifact(run, "empty.txt", b"");
    assert_eq!(alice.text(&file(empty, "empty.txt")).await.1, "");

    const LIMIT: usize = 10 * 1024 * 1024;
    let fits: Vec<u8> = (0..LIMIT).map(|index| b'a' + (index % 23) as u8).collect();
    let text = str::from_utf8(&fits).unwrap();
    let longer = format!("{text}b");
    for (id, path) in [
        (github.add_file_artifact(run, "fits.txt", &fits), "fits.txt"),
        (github.add_artifact(run, "fits", &[("a.txt", "a"), ("fits.txt", text)]), "fits.txt"),
    ] {
        assert!(alice.text(&file(id, path)).await.1 == text, "the file has other content");
    }
    let bytes = github.add_file_artifact(run, "bytes.bin", &[0xff, 0xfe, 0]);
    let damaged = github.add_archive(run, "damaged", b"PK not really".to_vec());
    for (id, path, code) in [
        (results, "missing.json", "not_found"),
        (page, "summary.json", "not_found"),
        (results, "", "invalid_request"),
        (bytes, "bytes.bin", "invalid_request"),
        (damaged, "a.txt", "invalid_request"),
        (github.add_file_artifact(run, "long.txt", longer.as_bytes()), "long.txt", "too_large"),
        (github.add_artifact(run, "long", &[("long.txt", &*longer)]), "long.txt", "too_large"),
        (404_404, "a.txt", "not_found"),
    ] {
        assert_eq!(alice.refused("GET", &file(id, path), None).await, code, "{path}");
    }
    assert_eq!(alice.refused("GET", &files(damaged), None).await, "invalid_request");

    // The filter finds one artifact among many.
    let list = format!("/repos/acme/web/runs/{run}/artifacts");
    assert_eq!(alice.all(&format!("{list}?name=fits.txt"), "name").await, ["fits.txt"]);
    assert_eq!(alice.all(&format!("{list}?name=none"), "name").await, [""; 0]);

    backend.github.advance_time(TimeDelta::days(91));
    let alice = backend.sign_in("alice").await;
    assert_eq!(alice.refused("GET", &files(results), None).await, "not_found");
    assert_eq!(alice.refused("GET", &file(page, "page.html"), None).await, "not_found");
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn only_the_needed_part_of_an_artifact_is_downloaded(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    let run = github.dispatch("web", DEPLOY, "main", "alice");
    let large = "0123456789".repeat(300_000);
    let mut files: Vec<_> = (0..10).map(|number| (format!("large/{number}"), &*large)).collect();
    files.insert(5, ("small.json".into(), "[7]"));
    let files: Vec<_> = files.iter().map(|(path, content)| (&**path, *content)).collect();
    let id = github.add_artifact(run, "results", &files);
    let file = format!("/repos/acme/web/artifacts/{id}/file?path=small.json");
    assert_eq!(alice.get(&file).await, json!([7]));
    let sent = github.artifact_bytes_sent("web", id);
    assert!(sent < 1_000_000, "{sent} bytes of 30 MB were downloaded");

    // A failed download is not the artifact's fault.
    let broken = github.add_artifact(run, "broken", &files);
    github.break_artifact("web", broken);
    let broken = format!("/repos/acme/web/artifacts/{broken}/file?path=small.json");
    assert_eq!(alice.refused("GET", &broken, None).await, "github_unavailable");

    // GitHub deletes the artifacts of a run when the whole run starts again.
    github.finish(run);
    alice.post(&format!("/repos/acme/web/runs/{run}/rerun"), json!({ "jobs": "all" })).await;
    assert_eq!(alice.refused("GET", &file, None).await, "not_found");
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn runs_can_be_filtered_and_paged(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    let mut ids: Vec<_> =
        (0..65).map(|_| github.dispatch("web", DEPLOY, "main", "alice")).collect();
    ids.reverse();
    let runs = "/repos/acme/web/runs";
    assert_eq!(alice.all(runs, "id").await, ids);

    github.finish(ids[3]);
    github.advance(ids[4]);
    github.push("web", "main", "bob", "Change", &[("a", "b")]);
    let deploy = github.workflow_id("web", DEPLOY);
    for (filter, count) in [
        ("status=success", 1),
        ("status=completed", 1),
        ("status=running", 1),
        ("status=timed_out", 0),
        ("event=push", 1),
        ("startedBy=bob", 1),
        ("branch=other%26event=push", 0),
        (&*format!("workflowId={deploy}"), 65),
        (&*format!("workflowId={deploy}&event=push"), 0),
    ] {
        assert_eq!(alice.all(&format!("{runs}?{filter}"), "id").await.len(), count, "{filter}");
    }
    assert_eq!(alice.refused("GET", &format!("{runs}?cursor=x"), None).await, "invalid_request");
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn environments_and_deployments(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    github.add_environment("web", "a / b&c", None);
    let (first, second) = (
        github.dispatch("web", DEPLOY, "main", "alice"),
        github.dispatch("web", DEPLOY, "main", "bob"),
    );
    github.finish(first);
    // The build job has three steps. Then the release job starts.
    for _ in 0..5 {
        github.advance(second);
    }

    let deployments = alice.get("/repos/acme/web/deployments").await;
    let latest = &deployments["items"][0];
    assert_eq!(
        *latest,
        json!({
            "id": latest["id"], "repo": { "owner": "acme", "name": "web" },
            "environment": "production", "ref": "main", "sha": github.head("web", "main"),
            "description": null, "state": "running", "createdBy": latest["createdBy"],
            "createdAt": latest["createdAt"], "updatedAt": latest["updatedAt"],
            "runId": second, "environmentUrl": null,
        })
    );
    assert_eq!(latest["createdBy"]["login"], "bob");
    assert_eq!(deployments["items"][1]["state"], "success");
    assert_eq!(deployments["items"][1]["runId"], first);

    let environments = alice.get("/repos/acme/web/environments").await;
    let environments = environments["items"].as_array().unwrap();
    let find = |name: &str| environments.iter().find(|each| each["name"] == name).unwrap();
    assert_eq!(find("production")["latestDeployment"], *latest);
    assert_eq!(find("production")["approval"], Value::Null);
    assert_eq!(find("a / b&c")["latestDeployment"], Value::Null);

    let count = async |filter: &str| {
        alice.all(&format!("/repos/acme/web/deployments?{filter}"), "id").await.len()
    };
    assert_eq!(count("environment=production").await, 2);
    assert_eq!(count("environment=staging").await, 0);
    assert_eq!(count(&format!("sha={}", github.head("web", "main"))).await, 2);
    assert_eq!(count(&format!("sha={}", "a".repeat(40))).await, 0);
    for _ in 0..20 {
        github.finish(github.dispatch("web", DEPLOY, "main", "alice"));
    }
    assert_eq!(count("").await, 22);
    let deployments = alice.get("/repos/acme/web/deployments").await;
    let replaced = &deployments["items"][1];
    assert_eq!(replaced["state"], "inactive");
    assert!(replaced["runId"].is_u64(), "{replaced}");
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn workflows_and_their_forms(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let (ci, deploy) = (github.workflow_id("web", CI), github.workflow_id("web", DEPLOY));

    let workflows = alice.get("/repos/acme/web/workflows").await;
    let expected = json!({
        "id": deploy, "repo": { "owner": "acme", "name": "web" }, "name": "Deploy",
        "path": DEPLOY, "enabled": true,
        "url": format!("{}/acme/web/blob/main/{DEPLOY}", github.urls().web),
    });
    assert!(workflows["items"].as_array().unwrap().contains(&expected), "{workflows}");

    let path = format!("/repos/acme/web/workflows/{deploy}");
    let form = alice.get(&format!("{path}/form")).await;
    assert_eq!(form["ref"], "main");
    assert_eq!(form["canStart"], json!({ "allowed": true, "reason": null }));
    let names: Vec<_> =
        form["inputs"].as_array().unwrap().iter().map(|each| &each["name"]).collect();
    assert_eq!(names, ["version", "region", "dry", "count"]);

    // Another branch can have another form.
    let changed = "on: workflow_dispatch\njobs: { a: { steps: [] } }";
    github.push("web", "feature/x&y", "alice", "Change", &[(DEPLOY, changed)]);
    let form = alice.get(&format!("{path}/form?ref=feature/x%26y")).await;
    assert_eq!((&form["ref"], &form["inputs"]), (&json!("feature/x&y"), &json!([])));

    let reason = async |person: &Person, path: &str| {
        let form = person.get(path).await;
        assert_eq!(form["canStart"]["allowed"], false, "{path}");
        form["canStart"]["reason"].as_str().unwrap().to_owned()
    };
    assert_eq!(reason(&bob, &format!("{path}/form")).await, "You need write access to this repo");
    assert_eq!(
        reason(&alice, &format!("{path}/form?ref=nope")).await,
        "nope does not have this workflow"
    );
    assert_eq!(
        reason(&alice, &format!("/repos/acme/web/workflows/{ci}/form")).await,
        "This workflow cannot be started by hand"
    );
    assert_eq!(alice.send("POST", &format!("{path}/disable"), None).await.0, 204);
    assert_eq!(reason(&alice, &format!("{path}/form")).await, "This workflow is disabled");
    let dispatch = Some(json!({ "ref": "main" }));
    assert_eq!(alice.refused("POST", &format!("{path}/dispatch"), dispatch).await, "conflict");
    assert_eq!(alice.send("POST", &format!("{path}/enable"), None).await.0, 204);
    assert_eq!(alice.get(&format!("{path}/form")).await["canStart"]["allowed"], true);
}

type Record = (String, String, String, Value, Option<String>, Option<Value>);

async fn records(database: &PgPool) -> Vec<Record> {
    let query = "select person_login, action, repo, details, outcome, result from audit_log
                 order by id";
    sqlx::query_as(query).fetch_all(database).await.unwrap()
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn changes_are_made_as_the_person_and_recorded(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let workflow = github.workflow_id("web", DEPLOY);
    let dispatch = format!("/repos/acme/web/workflows/{workflow}/dispatch");

    let inputs = json!({ "version": "hunter2", "dry": true, "count": 3 });
    let run = alice.post(&dispatch, json!({ "ref": "main", "inputs": inputs })).await["runId"]
        .as_u64()
        .unwrap();
    assert_eq!(github.run(run).started_by.login, "alice");
    let runs = "/repos/acme/web/runs";
    alice.post(&format!("{runs}/{run}/cancel"), json!({ "force": true })).await;
    let cancelled = alice.get(&format!("{runs}/{run}")).await;
    assert_eq!(cancelled["conclusion"], "cancelled");
    alice.post(&format!("{runs}/{run}/rerun"), json!({ "jobs": "failed" })).await;
    github.finish(run);
    let job = github.run(run).latest().jobs[1].id;
    alice.post(&format!("{runs}/{run}/rerun"), json!({ "jobs": "one", "jobId": job })).await;
    github.finish(run);
    assert_eq!(github.run(run).attempts.len(), 3);

    let refused = async |person: &Person, path: &str, body: Value| {
        person.refused("POST", path, Some(body)).await
    };
    let cancel = format!("{runs}/{run}/cancel");
    assert_eq!(refused(&bob, &cancel, json!({})).await, "forbidden");
    assert_eq!(refused(&alice, &cancel, json!({})).await, "conflict");
    // GitHub ignores case, and the record has one form for each repo.
    let shouted = dispatch.replace("acme/web", "ACME/Web");
    assert_eq!(refused(&alice, &shouted, json!({ "ref": "nope" })).await, "invalid_request");
    // Too long to be real, so this does not even get into the record.
    let long = "x".repeat(300);
    assert_eq!(refused(&alice, &dispatch, json!({ "ref": long })).await, "invalid_request");
    let inputs = json!({ "ref": "main", "inputs": { &long: "" } });
    assert_eq!(refused(&alice, &dispatch, inputs).await, "invalid_request");
    // The job is from another run, so the record would name the wrong one.
    let other = github.dispatch("web", DEPLOY, "main", "alice");
    let rerun = json!({ "jobs": "one", "jobId": job });
    assert_eq!(refused(&alice, &format!("{runs}/{other}/rerun"), rerun).await, "not_found");

    let record =
        |login: &str, action: &str, details: Value, outcome: &str, result: Option<Value>| {
            let text = str::to_owned;
            (text(login), text(action), text("acme/web"), details, Some(text(outcome)), result)
        };
    let started = json!({ "workflowId": workflow, "ref": "main",
        // What someone typed could be secret.
        "inputs": ["count", "dry", "version"] });
    let nowhere = json!({ "workflowId": workflow, "ref": "nope", "inputs": [] });
    let cancel = json!({ "runId": run, "force": false });
    assert_eq!(
        records(&database).await,
        [
            record("alice", "workflow.dispatch", started, "done", Some(json!({ "runId": run }))),
            record("alice", "run.cancel", json!({ "runId": run, "force": true }), "done", None),
            record("alice", "run.rerun", json!({ "runId": run, "jobs": "failed" }), "done", None),
            record(
                "alice",
                "run.rerun",
                json!({ "runId": run, "jobs": "one", "jobId": job }),
                "done",
                None
            ),
            record("bob", "run.cancel", cancel.clone(), "forbidden", None),
            record("alice", "run.cancel", cancel, "conflict", None),
            record("alice", "workflow.dispatch", nowhere, "invalid_request", None),
            record(
                "alice",
                "run.rerun",
                json!({ "runId": other, "jobs": "one", "jobId": job }),
                "not_found",
                None
            ),
        ]
    );
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn nothing_changes_without_a_record(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let alice = backend.sign_in("alice").await;
    let workflow = backend.github.workflow_id("web", DEPLOY);
    sqlx::query("drop table audit_log").execute(&database).await.unwrap();
    let dispatch = format!("/repos/acme/web/workflows/{workflow}/dispatch");
    let body = Some(json!({ "ref": "main" }));
    assert_eq!(alice.refused("POST", &dispatch, body).await, "internal");
    assert!(backend.github.active_runs().is_empty());
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn operators_can_switch_off_every_action(database: PgPool) {
    let actions = [
        ActionName::WorkflowDispatch,
        ActionName::WorkflowEnable,
        ActionName::WorkflowDisable,
        ActionName::RunRerun,
        ActionName::RunCancel,
    ];
    let backend = backend(&database, actions.to_vec()).await;
    let alice = backend.sign_in("alice").await;
    assert_eq!(alice.get("/session").await["disabledActions"], json!(actions));
    let run = backend.github.dispatch("web", DEPLOY, "main", "alice");
    let workflow = backend.github.workflow_id("web", DEPLOY);
    let workflow = format!("/repos/acme/web/workflows/{workflow}");
    let run = format!("/repos/acme/web/runs/{run}");
    for (path, body) in [
        (format!("{workflow}/dispatch"), json!({ "ref": "main" })),
        (format!("{workflow}/enable"), Value::Null),
        (format!("{workflow}/disable"), Value::Null),
        (format!("{run}/rerun"), json!({ "jobs": "all" })),
        (format!("{run}/cancel"), json!({})),
    ] {
        assert_eq!(alice.refused("POST", &path, Some(body)).await, "action_disabled", "{path}");
    }
    let form = alice.get(&format!("{workflow}/form")).await;
    assert_eq!(form["canStart"]["reason"], "Starting workflows is switched off here");
    assert_eq!(backend.github.active_runs().len(), 1);
    assert!(records(&database).await.is_empty());
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn other_github_data_comes_from_a_list_of_paths(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let alice = backend.sign_in("alice").await;
    let read = |path: &str| {
        let query =
            url::form_urlencoded::Serializer::new(String::new()).append_pair("path", path).finish();
        format!("/github?{query}")
    };
    let repo = alice.get(&read("/repos/ACME/web")).await;
    assert_eq!((&repo["data"]["name"], &repo["nextPath"]), (&json!("web"), &Value::Null));
    let file = alice.get(&read("/repos/acme/web/contents/docs/a%20b.md?ref=main")).await;
    assert_eq!(file["data"]["name"], "a b.md");

    backend.github.push("web", "fix/one", "alice", "Fix", &[("a", "b")]);
    let page = alice.get(&read("/repos/acme/web/branches?per_page=1")).await;
    assert_eq!(page["data"][0]["name"], "fix/one");
    let next = page["nextPath"].as_str().unwrap();
    assert_eq!(next, "/repos/acme/web/branches?per_page=1&page=2");
    let page = alice.get(&read(next)).await;
    assert_eq!((&page["data"][0]["name"], &page["nextPath"]), (&json!("main"), &Value::Null));

    for path in [
        "/user",
        "/user/installations",
        "/repos/other/web",
        "/repos/acme/web/../../../user",
        "/repos/acme/web/branches/%2e%2e",
        "/repos/acme/web/actions/secrets",
        "/repos/acme/web/zipball",
        "/repos/acme/web%2Factions%2Fsecrets",
        "/repos/acme/web/deployments/1%2Fx",
        "https://example.com/repos/acme/web",
        "//example.com/repos/acme/web",
        ".example.com/repos/acme/web",
    ] {
        assert_eq!(alice.refused("GET", &read(path), None).await, "invalid_request", "{path}");
    }
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn asking_again_is_free_when_nothing_changed(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let run = backend.github.dispatch("web", DEPLOY, "main", "alice");
    // One of these was used to sign in.
    backend.github.set_rate_limit(4);
    let path = format!("/repos/acme/web/runs/{run}");
    for _ in 0..10 {
        assert_eq!(alice.get(&path).await["state"], "queued");
    }
    backend.github.advance(run);
    assert_eq!(alice.get(&path).await["state"], "running");

    // A copy is only for the person who asked.
    assert_eq!(bob.get(&path).await["state"], "running");
    backend.github.set_access("web", "bob", None);
    assert_eq!(bob.refused("GET", &path, None).await, "not_found");

    // The last request of alice, and then none are left.
    alice.get("/repos/acme/web").await;
    let (status, body) = alice.send("GET", "/repos/acme/web/workflows", None).await;
    assert_eq!((status.as_u16(), &body["error"]["code"]), (429, &json!("rate_limited")));
    assert!(body["error"]["retryAt"].is_string());
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn bad_input_is_refused_in_the_api_error_format(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let alice = backend.sign_in("alice").await;
    let dispatch = "/repos/acme/web/workflows/3/dispatch";
    for (method, path, body) in [
        ("GET", "/repos/acme/web/runs?brnach=main", None),
        ("GET", "/repos/acme/web/runs?status=nope", None),
        ("GET", "/repos/acme/web/runs/abc", None),
        ("GET", "/repos/acme/a%2Fb", None),
        ("GET", "/repos/../web", None),
        ("GET", "/approvals?repo=../../x", None),
        ("GET", "/github?path=", None),
        ("POST", dispatch, None),
        ("POST", dispatch, Some(json!({ "ref": "main", "other": 1 }))),
        ("POST", dispatch, Some(json!({ "ref": "x".repeat(300_000) }))),
        ("POST", "/repos/acme/web/runs/3/rerun", Some(json!({ "jobs": "all", "jobId": 2 }))),
        ("POST", "/approvals/x/approve", Some(json!({ "sha": "main" }))),
    ] {
        assert_eq!(alice.refused(method, path, body).await, "invalid_request", "{method} {path}");
    }
    // An empty parameter counts as not given.
    for path in ["/repos/acme/web/runs?branch=&status=&workflowId=&cursor", "/repos?search="] {
        alice.get(path).await;
    }
    // Approvals are not built yet, but their input is checked already.
    for query in ["?repo=&state=&canApprove=&environment&cursor=", "?repo=acme/web&repo=acme%2Fapi"]
    {
        let path = format!("/approvals{query}");
        assert_eq!(alice.refused("GET", &path, None).await, "not_implemented", "{path}");
    }
}

/// Stands in front of the simulated GitHub, where the repo `acme/old` was renamed to `web`, and its
/// owner may have changed. Jobs ended long ago here.
async fn with_moved_repo(backend: &Backend, new_owner: &'static str) -> AppState {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (api, web) = (backend.github.urls().api, backend.github.urls().web);
    let client = reqwest::Client::builder()
        .user_agent("tests")
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let here = base.clone();
    let answer = async move |request: Request<Body>| {
        let (mut parts, body) = request.into_parts();
        let path = parts.uri.to_string();
        if let Some(rest) = path.strip_prefix("/repos/acme/old") {
            let status = if parts.method == "GET" { 301 } else { 307 };
            let location = format!("{here}/repositories/7{rest}");
            let answer =
                axum::http::Response::builder().status(status).header("location", location);
            return answer.body(Body::from("{}")).unwrap();
        }
        let target = path.replace("/repositories/7", "/repos/acme/web");
        parts.headers.remove("host");
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let request = client.request(parts.method, format!("{api}{target}"));
        let answer = request.headers(parts.headers).body(body).send().await.unwrap();
        let mut response = axum::http::Response::builder().status(answer.status());
        if let Some(location) = answer.headers().get("location") {
            response = response.header("location", location);
        }
        let mut text = answer.text().await.unwrap();
        if path == "/repositories/7" {
            text = text.replace(r#""login":"acme""#, &format!(r#""login":"{new_owner}""#));
        }
        if path.contains("/actions/jobs/") {
            let mut job: Value = serde_json::from_str(&text).unwrap_or_default();
            if job.is_object() {
                job["completed_at"] = json!("2026-01-01T00:00:00Z");
                text = job.to_string();
            }
        }
        response.body(Body::from(text)).unwrap()
    };
    let router = Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mut urls = GitHubUrls::simulated(&web.parse().unwrap(), &web.parse().unwrap());
    urls.api = base;
    AppState::new(backend.state.database.clone(), settings(urls, vec![]))
}

#[sqlx::test(migrator = "backend::MIGRATIONS")]
async fn a_repo_that_moved_is_found_only_within_the_organization(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let alice = backend.sign_in("alice").await;
    let run = backend.github.dispatch("web", DEPLOY, "main", "alice");
    backend.github.finish(run);
    let job = backend.github.run(run).latest().jobs[0].id;
    let (runs, log) =
        (format!("/repos/acme/old/runs/{run}"), format!("/repos/acme/old/jobs/{job}/log"));

    let renamed = with_moved_repo(&backend, "acme").await;
    let alice = Person { app: app_of(&renamed), ..alice };
    assert_eq!(alice.get("/repos/acme/old").await["name"], "web");
    assert_eq!(alice.get(&runs).await["id"], run);
    assert_eq!(alice.get(&log).await["status"], "available");
    backend.github.delete_logs(run);
    assert_eq!(alice.get(&log).await["status"], "expired");
    let cancel = format!("{runs}/cancel");
    assert_eq!(alice.refused("POST", &cancel, Some(json!({}))).await, "conflict");

    let transferred = with_moved_repo(&backend, "other").await;
    let alice = Person { app: app_of(&transferred), ..alice };
    for path in ["/repos/acme/old", &runs, &log, "/github?path=/repos/acme/old"] {
        assert_eq!(alice.refused("GET", path, None).await, "not_found", "{path}");
    }
}
