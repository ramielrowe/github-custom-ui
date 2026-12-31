//! Asks for deployments, approves them, and lets deploy jobs check that they were approved. This holds
//! the cases of the prototype that was tried on the real GitHub.

mod support;

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Query,
    http::{Request, StatusCode},
    routing::get,
};
use backend::{AppState, api::session::ActionName, app, github::GitHubUrls};
use github_simulator::{RepoInput, Role, Simulator};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashMap, process::Stdio};
use support::{Backend, Person, app_of, settings};
use tokio::net::TcpListener;
use tower::ServiceExt;

const HERE: &str = "https://ci.example.com";
const RULES: &str = ".github/approvals.yml";
const DEPLOY: &str = ".github/workflows/deploy.yml";
const RULES_FILE: &str = "
environments:
  production: { workflow: deploy.yml, approvers: [leads, release-approvers] }
  staging: { workflow: staging.yml, approvers: [release-approvers], allow-self-approval: true }
";
const DEPLOY_FILE: &str = "
name: Deploy
on: workflow_dispatch
jobs:
  deploy:
    environment: production
    permissions: { id-token: write }
    steps:
      - { id: approval, uses: ./.github/actions/check-approval }
      - { uses: actions/checkout@v7, with: { ref: '${{ steps.approval.outputs.sha }}' } }
      - run: ./deploy.sh
";

/// Alice, Bob and Carol can write to both repos, and Bob and Dan are approvers. Dan can only read,
/// and Eve sees nothing.
async fn backend(database: &PgPool, disabled_actions: Vec<ActionName>) -> Backend {
    let github = Simulator::start("acme").await;
    for login in ["alice", "bob", "carol", "dan", "eve"] {
        github.add_user(login);
    }
    github.set_team("release-approvers", &["bob", "dan"]);
    github.set_team("leads", &[]);
    let write = |login| (login, Role::Write);
    let access = [write("alice"), write("bob"), write("carol"), ("dan", Role::Read)];
    let staging = DEPLOY_FILE.replace("production", "staging");
    let files =
        [(RULES, RULES_FILE), (DEPLOY, DEPLOY_FILE), (".github/workflows/staging.yml", &staging)];
    for repo in ["web", "api"] {
        github.add_repo(repo, RepoInput { private: true, access: &access, files: &files });
        github.add_environment(repo, "production", Some(&["main"]));
        github.add_environment(repo, "staging", Some(&["main"]));
        github.protect(repo, 1);
    }
    support::start(database, github, disabled_actions).await
}

async fn ask(person: &Person, environment: &str) -> Value {
    let body = json!({ "environment": environment, "comment": " Ship it " });
    person.post("/repos/acme/web/approvals", body).await
}

fn path(approval: &Value, rest: &str) -> String {
    format!("/approvals/{}{rest}", approval["id"].as_str().unwrap())
}

fn decision(approval: &Value) -> Option<Value> {
    Some(json!({ "sha": approval["sha"] }))
}

async fn approve(person: &Person, approval: &Value) -> Value {
    person.post(&path(approval, "/approve"), decision(approval).unwrap()).await
}

/// Starts the job of the approved run, and gives the job's ID.
fn start_job(github: &Simulator, approval: &Value) -> u64 {
    let run = approval["run"]["id"].as_u64().unwrap();
    github.advance(run);
    github.run(run).latest().jobs[0].id
}

/// What the deploy job hears: the commit, or the code and the message of the error.
async fn check(state: &AppState, token: &str) -> Result<String, (u16, String)> {
    let request = Request::post("/deploy-check").header("authorization", format!("Bearer {token}"));
    let response = app(state.clone()).oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    if status == StatusCode::OK {
        return Ok(body["sha"].as_str().unwrap().to_owned());
    }
    Err((status.as_u16(), body["error"]["message"].as_str().unwrap().to_owned()))
}

async fn refusal(state: &AppState, token: &str) -> String {
    let (status, message) = check(state, token).await.unwrap_err();
    assert!([401, 403].contains(&status), "{status} {message}");
    message
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn an_approved_deployment_runs_once_with_the_approved_commit(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);

    let approved_sha = github.head("web", "main");
    let asked = ask(&alice, "Production").await;
    assert_eq!(asked["state"], "requested");
    assert_eq!(asked["sha"], approved_sha);
    assert_eq!(asked["environment"], "production", "GitHub's own spelling");
    assert_eq!(asked["requestedBy"]["login"], "alice");
    assert_eq!(asked["comment"], "Ship it");
    assert_eq!(asked["canCancel"]["allowed"], true);
    assert_eq!(asked["run"], Value::Null);
    assert_eq!(github.active_runs().len(), 0);

    // Something else lands before the approval, and must not be deployed.
    github.push("web", "main", "alice", "Later", &[("later", "1")]);
    let body = json!({ "sha": approved_sha, "comment": "Looks good" });
    let approved = bob.post(&path(&asked, "/approve"), body).await;
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["decisions"][0]["verdict"], "approved");
    assert_eq!(approved["decisions"][0]["by"]["login"], "bob");
    assert_eq!(approved["decisions"][0]["comment"], "Looks good");
    let run = approved["run"]["id"].as_u64().unwrap();
    assert_eq!(asked["deployedSha"], Value::Null);
    assert_eq!(github.active_runs(), [run]);
    assert_eq!(github.run(run).started_by.login, "bob", "GitHub shows who approved");

    let job = start_job(github, &approved);
    let token = github.oidc_token(job, HERE);
    assert_eq!(check(&backend.state, &token).await, Ok(approved_sha.clone()));
    // The answer can get lost on the way, so the same step can ask again. Nothing else can.
    assert_eq!(check(&backend.state, &token).await, Ok(approved_sha.clone()));
    let second = github.oidc_token(job, HERE);
    assert_eq!(refusal(&backend.state, &second).await, "This approval was already used");
    assert_eq!(alice.get(&path(&asked, "")).await["state"], "deploying");

    github.finish(run);
    let done = alice.get(&path(&asked, "")).await;
    assert_eq!((&done["state"], &done["outcome"]), (&json!("done"), &json!("success")));
    assert_eq!(done["warning"], Value::Null);
    let latest = alice.get("/repos/acme/web/environments").await;
    let latest = latest["items"].as_array().unwrap().iter();
    let latest = latest.map(|each| &each["latestDeployment"]).find(|each| !each.is_null()).unwrap();
    assert_eq!((&latest["runId"], &latest["sha"]), (&json!(run), &json!(approved_sha)));

    assert_eq!(ask(&alice, "production").await["deployedSha"], approved_sha);

    // A re-run needs a new approval, and an old token does not help.
    alice.post(&format!("/repos/acme/web/runs/{run}/rerun"), json!({ "jobs": "all" })).await;
    github.advance(run);
    let job = github.run(run).latest().jobs[0].id;
    let token = github.oidc_token(job, HERE);
    assert_eq!(refusal(&backend.state, &token).await, "A re-run needs a new approval");
    let first = github.oidc_token_with(job, HERE, json!({ "run_attempt": "1" }));
    assert_eq!(refusal(&backend.state, &first).await, "This approval was already used");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_run_that_nobody_approved_is_refused(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let run = github.dispatch("web", DEPLOY, "main", "bob");
    github.advance(run);
    let token = github.oidc_token(github.run(run).latest().jobs[0].id, HERE);
    let message = refusal(&backend.state, &token).await;
    assert_eq!(message, "No approval exists for this run");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn only_the_right_token_uses_an_approval(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let job = start_job(github, &approved);
    let now = github.now().timestamp();

    for wrong in [
        json!({ "repository": "acme/other" }),
        json!({ "repository_id": "1" }),
        json!({ "ref": "refs/heads/other" }),
        json!({ "ref": "refs/tags/main" }),
        json!({ "workflow_ref": "acme/web/.github/workflows/other.yml@refs/heads/main" }),
        json!({ "workflow_ref": format!("acme/web/{DEPLOY}@refs/heads/other") }),
        json!({ "event_name": "push" }),
        json!({ "environment": "staging" }),
        json!({ "environment": null }),
        json!({ "run_id": "1" }),
        json!({ "run_id": "x" }),
        json!({ "run_attempt": "2" }),
        json!({ "aud": "https://elsewhere.example.com" }),
        json!({ "iss": "https://elsewhere.example.com" }),
        json!({ "exp": now - 60 }),
        json!({ "exp": null }),
        json!({ "nbf": now + 120 }),
    ] {
        let token = github.oidc_token_with(job, HERE, wrong.clone());
        let message = refusal(&backend.state, &token).await;
        assert!(!message.is_empty(), "{wrong}");
    }

    let elsewhere = github.oidc_token(job, "https://elsewhere.example.com");
    assert!(refusal(&backend.state, &elsewhere).await.contains("for another address"));

    let good = github.oidc_token(job, HERE);
    let parts: Vec<_> = good.split('.').collect();
    let none = format!("eyJhbGciOiJub25lIiwia2lkIjoic2ltdWxhdGVkIn0.{}.", parts[1]);
    let hmac = format!("eyJhbGciOiJIUzI1NiIsImtpZCI6InNpbXVsYXRlZCJ9.{}.{}", parts[1], parts[2]);
    // Another simulator has another key with the same name.
    let elsewhere = Simulator::start("acme").await;
    elsewhere.add_user("bob");
    let files = [(DEPLOY, DEPLOY_FILE)];
    elsewhere.add_repo(
        "web",
        RepoInput { private: true, access: &[("bob", Role::Write)], files: &files },
    );
    let run = elsewhere.dispatch("web", DEPLOY, "main", "bob");
    elsewhere.advance(run);
    let other_job = elsewhere.run(run).latest().jobs[0].id;
    let same_claims = json!({
        "iss": github.urls().oidc, "run_id": approved["run"]["id"].to_string(),
        "repository_id": alice.get("/repos/acme/web").await["id"].to_string(),
    });
    let foreign = elsewhere.oidc_token_with(other_job, HERE, same_claims);
    for wrong in ["", "x", "a.b.c", &none, &hmac, &foreign] {
        refusal(&backend.state, wrong).await;
    }

    // None of these used it up. Repos can choose the form of the subject.
    let plain = json!({ "sub": "repo:acme/web:environment:production" });
    let token = github.oidc_token_with(job, HERE, plain);
    assert!(check(&backend.state, &token).await.is_ok());
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_job_that_is_early_or_meets_trouble_can_ask_again(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let token = github.oidc_token(start_job(github, &approved), HERE);

    // As long as GitHub has not told us the run.
    sqlx::query("update approvals set run_id = null").execute(&database).await.unwrap();
    assert_eq!(check(&backend.state, &token).await.unwrap_err().0, 409);
    sqlx::query("update approvals set decided_at = now() - interval '3 minutes'")
        .execute(&database)
        .await
        .unwrap();
    assert_eq!(check(&backend.state, &token).await.unwrap_err().0, 403);
    // Nobody will ever know, so it does not stay open.
    let lost = alice.get(&path(&approved, "")).await;
    assert_eq!((&lost["state"], &lost["outcome"]), (&json!("done"), &json!("failure")));

    // A run that waited on GitHub for days is a surprise.
    github.push("web", "main", "alice", "More", &[("more", "1")]);
    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let late = github.oidc_token(start_job(github, &approved), HERE);
    sqlx::query(
        "update approvals set decided_at = now() - interval '25 hours' where run_id is not null",
    )
    .execute(&database)
    .await
    .unwrap();
    assert_eq!(refusal(&backend.state, &late).await, "This approval is more than a day old");

    let web = github.urls().web.parse().unwrap();
    let mut urls = GitHubUrls::simulated(&web, &web);
    urls.oidc = "http://127.0.0.1:1".into();
    let state = AppState::new(database, settings(urls, vec![]));
    assert_eq!(check(&state, &token).await.unwrap_err().0, 502);
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn only_other_members_of_the_team_can_approve(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let alice = backend.sign_in("alice").await;
    let bob = backend.sign_in("bob").await;
    let carol = backend.sign_in("carol").await;
    let dan = backend.sign_in("dan").await;
    let eve = backend.sign_in("eve").await;

    let asked = ask(&alice, "production").await;
    let (approve_path, reject_path) = (path(&asked, "/approve"), path(&asked, "/reject"));
    let refused =
        async |person: &Person, path: &str| person.refused("POST", path, decision(&asked)).await;
    for person in [&alice, &carol, &dan] {
        assert_eq!(refused(person, &approve_path).await, "forbidden");
        assert_eq!(refused(person, &reject_path).await, "forbidden");
        let seen = person.get(&path(&asked, "")).await;
        assert_eq!(seen["canApprove"]["allowed"], false);
        assert!(seen["canApprove"]["reason"].is_string());
    }
    assert_eq!(refused(&eve, &approve_path).await, "not_found");
    assert_eq!(eve.refused("GET", &path(&asked, ""), None).await, "not_found");
    assert_eq!(eve.refused("GET", "/approvals/999", None).await, "not_found");
    assert_eq!(eve.get("/approvals").await["items"], json!([]));
    assert_eq!(eve.get("/approvals?repo=acme/web").await["items"], json!([]));

    // An invitation to the team is not enough.
    github.invite_to_team("release-approvers", "carol");
    assert_eq!(refused(&carol, &approve_path).await, "forbidden");
    // Someone cannot approve what they asked for, even as a member.
    github.push("web", "main", "alice", "More", &[("more", "1")]);
    let own = ask(&bob, "production").await;
    let reason = "You cannot approve your own request for this environment";
    assert_eq!(own["canApprove"]["reason"], reason);
    let (_, body) = bob.send("POST", &path(&own, "/approve"), decision(&own)).await;
    assert_eq!(body["error"]["message"], reason);

    // The person looked at another commit.
    let other = Some(json!({ "sha": "a".repeat(40) }));
    assert_eq!(bob.refused("POST", &approve_path, other).await, "conflict");
    assert_eq!(github.active_runs().len(), 0);

    // Of many clicks at once, one starts a run.
    let click = || bob.send("POST", &approve_path, decision(&asked));
    let answers = futures_util::future::join_all((0..8).map(|_| click())).await;
    let good = answers.iter().filter(|(status, _)| status.is_success()).count();
    assert_eq!((good, github.active_runs().len()), (1, 1), "{answers:?}");

    // For staging, the rules allow it.
    let own = ask(&bob, "staging").await;
    assert_eq!(approve(&bob, &own).await["state"], "approved");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn the_rules_on_the_default_branch_count_at_the_time_of_the_approval(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let asked = ask(&alice, "production").await;
    let approve_path = path(&asked, "/approve");

    // Rules on another branch mean nothing.
    let lax = RULES_FILE.replace("release-approvers", "everyone");
    github.push("web", "other", "alice", "Lax", &[(RULES, &lax)]);
    assert_eq!(bob.get(&path(&asked, "")).await["canApprove"]["allowed"], true);
    let without = "environments: { staging: { workflow: staging.yml, approvers: [leads] } }";
    for (rules, code) in
        [(&*lax, "forbidden"), ("environments: 5", "conflict"), (without, "conflict")]
    {
        github.push("web", "main", "alice", "Change the rules", &[(RULES, rules)]);
        assert_eq!(bob.refused("POST", &approve_path, decision(&asked)).await, code, "{rules}");
    }
    assert_eq!(github.active_runs().len(), 0);

    // A mistake in the file must not look like no approval was needed.
    github.push("web", "main", "alice", "Break the rules", &[(RULES, "environments: 5")]);
    let environments = alice.get("/repos/acme/web/environments").await;
    for environment in environments["items"].as_array().unwrap() {
        let reason = environment["approval"]["canRequest"]["reason"].as_str().unwrap();
        assert!(reason.starts_with("The file .github/approvals.yml has a mistake"), "{reason}");
    }
    let body = json!({ "environment": "production" });
    let code = alice.refused("POST", "/repos/acme/web/approvals", Some(body)).await;
    assert_eq!(code, "conflict");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_request_names_a_commit_of_the_default_branch(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, dan) = (backend.sign_in("alice").await, backend.sign_in("dan").await);
    let approvals = "/repos/acme/web/approvals";
    let old = github.head("web", "main");
    let other = github.push("web", "other", "alice", "Unreviewed", &[("a", "1")]);
    let new = github.push("web", "main", "alice", "New", &[("b", "1")]);

    let body =
        |environment: &str, sha: &str| Some(json!({ "environment": environment, "sha": sha }));
    for wrong in [&other, &"a".repeat(40)] {
        let code = alice.refused("POST", approvals, body("production", wrong)).await;
        assert_eq!(code, "invalid_request");
    }
    for environment in ["nowhere", "../production"] {
        let code = alice.refused("POST", approvals, body(environment, &new)).await;
        assert_eq!(code, "invalid_request");
    }
    // Asking needs write access.
    assert_eq!(dan.refused("POST", approvals, body("production", &new)).await, "forbidden");

    let rollback = alice.post(approvals, body("production", &old).unwrap()).await;
    assert_eq!(rollback["sha"], old);
    // The same one again would only make two people approve it.
    assert_eq!(alice.refused("POST", approvals, body("Production", &old)).await, "conflict");
    alice.post(approvals, body("production", &new).unwrap()).await;
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn requests_can_be_rejected_and_withdrawn(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);

    let first = ask(&alice, "production").await;
    let body = json!({ "sha": first["sha"], "comment": "Not on a Friday" });
    let rejected = bob.post(&path(&first, "/reject"), body).await;
    assert_eq!(rejected["state"], "rejected");
    assert_eq!(rejected["decisions"][0]["verdict"], "rejected");
    assert_eq!(rejected["decisions"][0]["comment"], "Not on a Friday");
    let second = ask(&alice, "production").await;
    assert_eq!(bob.refused("POST", &path(&second, "/cancel"), None).await, "forbidden");
    let withdrawn = alice.post(&path(&second, "/cancel"), Value::Null).await;
    assert_eq!((&withdrawn["state"], &withdrawn["decisions"]), (&json!("cancelled"), &json!([])));

    for over in [&first, &second] {
        for action in ["/approve", "/reject"] {
            assert_eq!(bob.refused("POST", &path(over, action), decision(over)).await, "conflict");
        }
        assert_eq!(alice.refused("POST", &path(over, "/cancel"), None).await, "conflict");
    }
    assert_eq!(backend.github.active_runs().len(), 0);

    type Record = (String, String, String, Value, Option<String>);
    let query = "select person_login, action, repo, details, outcome from audit_log order by id";
    let records: Vec<Record> = sqlx::query_as(query).fetch_all(&database).await.unwrap();
    let done: Vec<_> = records
        .iter()
        .filter(|record| record.4.as_deref() == Some("done"))
        .map(|record| (&*record.0, &*record.1, &*record.2))
        .collect();
    assert_eq!(
        done,
        [
            ("alice", "approval.request", "acme/web"),
            ("bob", "approval.reject", "acme/web"),
            ("alice", "approval.request", "acme/web"),
            ("alice", "approval.cancel", "acme/web"),
        ]
    );
    // Attempts that were refused are there too, but never a comment.
    assert_eq!(records.len(), 4 + 1 + 6);
    assert_eq!(records[1].3["sha"], first["sha"]);
    assert!(records.iter().all(|record| !record.3.to_string().contains("Friday")));
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn lists_have_parts_and_filters(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let mut ids = Vec::new();
    for number in 0..35 {
        github.push("web", "main", "alice", "More", &[("a", &number.to_string())]);
        ids.push(ask(&alice, "production").await["id"].clone());
    }
    let own = ask(&bob, "staging").await;
    let body = json!({ "environment": "staging" });
    let elsewhere = alice.post("/repos/acme/api/approvals", body).await;
    alice.post(&path(&elsewhere, "/cancel"), Value::Null).await;

    let mut newest_first = ids.clone();
    newest_first.extend([own["id"].clone(), elsewhere["id"].clone()]);
    newest_first.reverse();
    assert_eq!(alice.get("/approvals").await["items"].as_array().unwrap().len(), 30);
    assert_eq!(alice.all("/approvals", "id").await, newest_first);
    assert_eq!(bob.all("/approvals?repo=acme/web", "id").await, newest_first[1..]);
    assert_eq!(bob.all("/approvals?repo=acme/web&repo=acme/none", "id").await.len(), 36);
    assert_eq!(bob.all("/approvals?environment=Staging", "id").await, newest_first[..2]);
    let cancelled = [elsewhere["id"].clone()];
    assert_eq!(bob.all("/approvals?state=cancelled&state=done", "id").await, cancelled);
    assert_eq!(bob.all("/approvals?canApprove=true&repo=acme/web", "id").await.len(), 36);
    assert_eq!(bob.all("/approvals?canApprove=true&state=done", "id").await.len(), 0);
    assert_eq!(alice.all("/approvals?canApprove=true", "id").await.len(), 0);

    // Repos without approvals are not asked for, but with many the list has to be right too.
    for number in 0..11_i64 {
        let query = "insert into approvals (repo_id, repo_owner, repo_name, environment,
                environment_key, sha, requested_by_id, requested_by_login, requested_by_avatar)
             values ($1, 'acme', 'hidden', 'production', 'production', 'x', 1, 'a', 'a')";
        sqlx::query(query).bind(900_000 + number).execute(&database).await.unwrap();
    }
    assert_eq!(alice.all("/approvals", "id").await, newest_first);

    // One repo with trouble does not hide the others.
    let state = with_trouble(&backend, "/repos/acme/api/contents", 403).await;
    let alice = Person { app: app_of(&state), ..alice };
    let body = json!({ "environment": "staging" });
    let code = alice.refused("POST", "/repos/acme/api/approvals", Some(body)).await;
    assert_eq!(code, "conflict");
    sqlx::query("update approvals set state = 'requested' where id = $1")
        .bind(elsewhere["id"].as_str().unwrap().parse::<i64>().unwrap())
        .execute(&database)
        .await
        .unwrap();
    let list = alice.get("/approvals").await;
    assert_eq!(list["items"][0]["id"], elsewhere["id"]);
    let reason = &list["items"][0]["canApprove"]["reason"];
    assert_eq!(reason, "The file .github/approvals.yml cannot be read");

    // An approval stays with its repo when that gets another name, also if another repo takes the old one.
    let rename = "update approvals set repo_name = 'api' where repo_name = 'web'";
    for ask_first in [path(&own, ""), "/approvals".into()] {
        sqlx::query(rename).execute(&database).await.unwrap();
        alice.get(&ask_first).await;
        assert_eq!(alice.get(&path(&own, "")).await["repo"]["name"], "web");
        assert_eq!(alice.all("/approvals", "id").await, newest_first);
    }

    // Whoever loses a repo loses its approvals too.
    github.set_access("web", "bob", None);
    assert_eq!(bob.all("/approvals", "id").await, cancelled);
    assert_eq!(bob.refused("GET", &path(&own, ""), None).await, "not_found");
}

/// Stands in front of the simulated GitHub, and has trouble with addresses that contain some text.
async fn with_trouble(backend: &Backend, place: &'static str, status: u16) -> AppState {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (api, web) = (backend.github.urls().api, backend.github.urls().web);
    let client = reqwest::Client::builder().user_agent("tests").no_proxy().build().unwrap();
    let answer = async move |request: Request<Body>| {
        let (mut parts, body) = request.into_parts();
        let answer = axum::http::Response::builder();
        if parts.uri.path().contains(place) {
            return answer.status(status).body(Body::from("{}")).unwrap();
        }
        parts.headers.remove("host");
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let request = client.request(parts.method, format!("{api}{}", parts.uri));
        let result = request.headers(parts.headers).body(body).send().await.unwrap();
        let answer = answer.status(result.status());
        answer.body(Body::from(result.bytes().await.unwrap())).unwrap()
    };
    let router = Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, router).await });
    let web = web.parse().unwrap();
    let mut urls = GitHubUrls::simulated(&web, &web);
    urls.api = base;
    AppState::new(backend.state.database.clone(), settings(urls, vec![]))
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn a_deployment_that_does_not_start_gives_nobody_an_approval(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let asked = ask(&alice, "production").await;
    let approve_path = path(&asked, "/approve");

    // GitHub said no, so nothing runs and someone can try again.
    let refusing = with_trouble(&backend, "/dispatches", 422).await;
    let bob = Person { app: app_of(&refusing), ..bob };
    let code = bob.refused("POST", &approve_path, decision(&asked)).await;
    assert_eq!(code, "invalid_request");
    let still = alice.get(&path(&asked, "")).await;
    assert_eq!((&still["state"], &still["decisions"]), (&json!("requested"), &json!([])));

    // It could have started here, so the approval must not stay good for whatever runs.
    let broken = with_trouble(&backend, "/dispatches", 502).await;
    let bob = Person { app: app_of(&broken), ..bob };
    let code = bob.refused("POST", &approve_path, decision(&asked)).await;
    assert_eq!(code, "github_unavailable");
    let over = alice.get(&path(&asked, "")).await;
    assert_eq!((&over["state"], &over["outcome"]), (&json!("done"), &json!("failure")));
    let github = &backend.github;
    let run = github.dispatch("web", DEPLOY, "main", "bob");
    github.advance(run);
    let token = github.oidc_token(github.run(run).latest().jobs[0].id, HERE);
    assert_eq!(refusal(&backend.state, &token).await, "No approval exists for this run");
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn the_end_of_a_run_is_the_end_of_its_deployment(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);

    // The workflow ran to its end, and never asked.
    let approved = approve(&bob, &ask(&alice, "production").await).await;
    github.finish(approved["run"]["id"].as_u64().unwrap());
    let done = alice.get("/approvals").await["items"][0].clone();
    assert_eq!((&done["state"], &done["outcome"]), (&json!("done"), &json!("success")));
    assert!(done["warning"].as_str().unwrap().contains("never checked its approval"));

    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let token = github.oidc_token(start_job(github, &approved), HERE);
    assert!(check(&backend.state, &token).await.is_ok());
    github.fail(approved["run"]["id"].as_u64().unwrap());
    let done = alice.get(&path(&approved, "")).await;
    assert_eq!((&done["state"], &done["outcome"]), (&json!("done"), &json!("failure")));

    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let token = github.oidc_token(start_job(github, &approved), HERE);
    let run = &approved["run"]["id"];
    alice.post(&format!("/repos/acme/web/runs/{run}/cancel"), json!({ "force": true })).await;
    let done = alice.get(&path(&approved, "")).await;
    assert_eq!((&done["state"], &done["outcome"]), (&json!("done"), &json!("cancelled")));
    // Its token lives on for some minutes.
    refusal(&backend.state, &token).await;
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn environments_say_how_they_are_protected(database: PgPool) {
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, dan) = (backend.sign_in("alice").await, backend.sign_in("dan").await);
    let policy = async |person: &Person| {
        let list = person.get("/repos/acme/web/environments").await;
        let mut list = list["items"].as_array().unwrap().iter();
        list.find(|each| each["name"] == "production").unwrap()["approval"].clone()
    };
    assert_eq!(
        policy(&alice).await,
        json!({
            "style": "app_run", "approverTeams": ["leads", "release-approvers"],
            "allowSelfApproval": false, "canRequest": { "allowed": true, "reason": null },
            "canChooseCommit": true, "warnings": [],
        })
    );
    let reason = policy(&dan).await["canRequest"]["reason"].clone();
    assert_eq!(reason, "You need write access to this repo");
    let form = github.workflow_id("web", DEPLOY);
    let form = alice.get(&format!("/repos/acme/web/workflows/{form}/form")).await;
    assert!(form["canStart"]["reason"].as_str().unwrap().contains("needs an approval"));

    let warnings = async || {
        let warnings = policy(&alice).await["warnings"].clone();
        let warnings: Vec<String> = serde_json::from_value(warnings).unwrap();
        warnings.join("\n")
    };
    for (branches, warning) in [
        (None, "Every branch can deploy here"),
        (Some(&["main", "other"][..]), "Others can deploy here too: other"),
        (Some(&["other"][..]), "main cannot deploy here"),
        (Some(&["ma*"][..]), "Others can deploy here too: ma*"),
    ] {
        github.add_environment("web", "production", branches);
        assert!(warnings().await.contains(warning), "{warning}");
    }
    github.add_environment("web", "production", Some(&["main"]));

    let quick = ".github/workflows/quick.yml";
    for (job, warning) in [
        ("{ environment: Production, steps: [{ run: a }] }", "without checking the approval"),
        (
            "{ environment: '${{ inputs.x }}', steps: [{ run: a }] }",
            "can deploy to any environment",
        ),
        (
            "{ environment: production, steps: [{ uses: ./x/check-approval }] }",
            "does not use the commit that was approved",
        ),
    ] {
        let file = format!("on: push\njobs: {{ ship: {job} }}");
        github.push("web", "main", "alice", "Change", &[(quick, &file)]);
        let warnings = warnings().await;
        assert!(warnings.contains("The job ship in quick.yml"), "{warnings}");
        assert!(warnings.contains(warning), "{warnings}");
    }
    let harmless = "on: push\njobs: { ship: { environment: staging2, steps: [{ run: a }] } }";
    github.push("web", "main", "alice", "Change", &[(quick, harmless)]);
    assert_eq!(warnings().await, "");

    github.protect("web", 0);
    assert!(warnings().await.contains("need no review"));
    let deletion = json!({ "type": "deletion" });
    github.set_branch_rules("web", vec![deletion], false);
    assert!(warnings().await.contains("need no review"));
    github.set_branch_rules("web", vec![], true);
    assert!(warnings().await.contains("Check on GitHub that changes to main need a review"));
    let parameters = json!({ "required_approving_review_count": 1 });
    let rule = json!({ "type": "pull_request", "parameters": parameters });
    github.set_branch_rules("web", vec![rule.clone()], false);
    assert!(warnings().await.contains("after its review"));
    github.set_branch_rules("web", vec![rule], true);
    assert!(warnings().await.contains("also after a later push"));
    github.protect("web", 1);

    // Trouble with the warnings does not hide the environments.
    for (place, warning) in [
        ("/rules/", "The rules for main on GitHub could not be read"),
        ("/deployment-branch-policies", "GitHub did not say which branches can deploy"),
        ("/contents/.github/workflows", "The workflows could not be read"),
    ] {
        let state = with_trouble(&backend, place, 403).await;
        let alice = Person { app: app_of(&state), cookie: alice.cookie.clone(), id: alice.id };
        let policy = policy(&alice).await;
        assert_eq!(policy["canRequest"]["allowed"], true, "{place}");
        assert!(policy["warnings"][0].as_str().unwrap().contains(warning), "{policy}");
    }

    let missing = RULES_FILE.replace("deploy.yml", "missing.yml");
    let trigger = "on: { workflow_dispatch: { inputs: { v: { required: true } } } }";
    let asking = DEPLOY_FILE.replace("on: workflow_dispatch", trigger);
    let pushed = "on: push\njobs: { a: { steps: [{ run: a }] } }";
    for (files, expected) in [
        ([(RULES, &*missing)], "has no workflow missing.yml"),
        ([(DEPLOY, pushed)], "The workflow deploy.yml cannot be started by hand"),
        ([(DEPLOY, &*asking)], "The workflow deploy.yml needs a value for v"),
    ] {
        github.push("web", "main", "alice", "Change", &files);
        let reason = policy(&alice).await["canRequest"]["reason"].clone();
        assert!(reason.as_str().unwrap().contains(expected), "{reason}");
        github.push("web", "main", "alice", "Back", &[(RULES, RULES_FILE), (DEPLOY, DEPLOY_FILE)]);
    }
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn operators_can_switch_off_approvals(database: PgPool) {
    let actions = [
        ActionName::ApprovalRequest,
        ActionName::ApprovalApprove,
        ActionName::ApprovalReject,
        ActionName::ApprovalCancel,
    ];
    let backend = backend(&database, actions.to_vec()).await;
    let bob = backend.sign_in("bob").await;
    let web = backend.github.urls().web.parse().unwrap();
    let open = settings(GitHubUrls::simulated(&web, &web), vec![]);
    let alice = backend.sign_in("alice").await;
    let alice = Person { app: app_of(&AppState::new(database, open)), ..alice };
    let asked = ask(&alice, "production").await;
    for action in ["/approve", "/reject"] {
        let code = bob.refused("POST", &path(&asked, action), decision(&asked)).await;
        assert_eq!(code, "action_disabled");
    }
    assert_eq!(bob.refused("POST", &path(&asked, "/cancel"), None).await, "action_disabled");
    let body = Some(json!({ "environment": "production" }));
    assert_eq!(bob.refused("POST", "/repos/acme/web/approvals", body).await, "action_disabled");
    let seen = bob.get(&path(&asked, "")).await;
    assert_eq!(seen["canApprove"]["reason"], "This is switched off here");
}

/// Runs the script that deploy jobs use, with the backend and GitHub's token service at `url`. Gives
/// what it prints and what it hands on.
async fn run_action(url: &str, request_url: &str) -> (bool, String, String) {
    let file = include_str!("../../../actions/check-approval/action.yml");
    let script = file.split_once("run: |\n").unwrap().1;
    let output = std::env::temp_dir().join(format!("check-approval-{}", rand_name()));
    std::fs::write(&output, "").unwrap();
    let child = tokio::process::Command::new("bash")
        .args(["-c", script])
        .env("APPROVAL_URL", url)
        .env("APPROVAL_WAIT", "0.05")
        .env("GITHUB_OUTPUT", &output)
        .env("ACTIONS_ID_TOKEN_REQUEST_URL", request_url)
        .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "request-token")
        .env("no_proxy", "127.0.0.1")
        .stdin(Stdio::null())
        .output();
    let child = child.await.unwrap();
    let handed_on = std::fs::read_to_string(&output).unwrap();
    std::fs::remove_file(output).unwrap();
    let printed = [child.stdout, child.stderr].concat();
    (child.status.success(), String::from_utf8(printed).unwrap(), handed_on)
}

fn rand_name() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    format!("{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

#[sqlx::test(migrator = "backend::database::MIGRATIONS")]
async fn the_step_for_deploy_jobs_stops_what_was_not_approved(database: PgPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = format!("http://{}", listener.local_addr().unwrap());
    let backend = backend(&database, vec![]).await;
    let github = &backend.github;
    let (alice, bob) = (backend.sign_in("alice").await, backend.sign_in("bob").await);
    let approved = approve(&bob, &ask(&alice, "production").await).await;
    let job = start_job(github, &approved);

    let web = github.urls().web.parse().unwrap();
    let mut settings = settings(GitHubUrls::simulated(&web, &web), vec![]);
    settings.webhook_url = Some(format!("{here}/webhooks/github").parse().unwrap());
    let state = AppState::new(database.clone(), settings);
    let simulator = github.clone();
    let tokens = async move |Query(query): Query<HashMap<String, String>>,
                             request: Request<Body>| {
        assert_eq!(request.headers()["authorization"], "Bearer request-token");
        let token = simulator.oidc_token(job, &query["audience"]);
        axum::Json(json!({ "value": token, "count": 1 }))
    };
    let router = app(state).route("/token", get(tokens));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let request_url = format!("{here}/token?api-version=2.0");

    let (good, printed, handed_on) = run_action(&format!("{here}/"), &request_url).await;
    assert!(good, "{printed}");
    assert_eq!(handed_on, format!("sha={}\n", approved["sha"].as_str().unwrap()));
    // GitHub hides it from the log after this line.
    let (_, mask) = printed.split_once("::add-mask::").unwrap();
    let (token, rest) = mask.split_once('\n').unwrap();
    assert!(token.starts_with("ey") && !rest.contains(token));

    let stopped = async |url: &str, request_url: &str, reason: &str| {
        let (good, printed, handed_on) = run_action(url, request_url).await;
        assert!(!good && handed_on.is_empty(), "{printed}");
        assert!(printed.contains(&format!("::error::{reason}")), "{printed}");
    };
    stopped(&here, &request_url, "Not approved (403): This approval was already used").await;
    stopped(&here, "", "The job needs the permission id-token: write").await;
    stopped("ci.example.com", &request_url, "The input url").await;
    stopped("http://ci.example.com", &request_url, "The input url").await;
    stopped("http://127.0.0.1:1", &request_url, "Not approved (000)").await;
}
