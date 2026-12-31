//! A simulated GitHub with some example content, for local development.

use anyhow::Context;
use chrono::{TimeDelta, Utc};
use github_simulator::{RepoInput, Role, Simulator, Status, Step, Urls};
use serde_json::{Value, json};
use std::{collections::HashMap, env, fs, time::Duration};
use tokio::net::TcpListener;

const CI: &str = "name: CI
on:
  push:
  workflow_dispatch:
jobs:
  test:
    steps:
      - run: npm ci
      - run: npm test
  lint:
    steps:
      - run: npm run lint
";

const DEPLOY: &str = "name: Deploy
on:
  workflow_dispatch:
    inputs:
      version:
        description: What to deploy
        required: true
        default: latest
      region:
        type: choice
        options: [us, eu]
        default: us
      dry_run:
        type: boolean
        default: false
jobs:
  staging:
    environment: staging
    steps:
      - name: Deploy to staging
        run: ./deploy.sh staging
";

const RELEASE: &str = "name: Release
on: workflow_dispatch
jobs:
  production:
    environment: production
    permissions:
      contents: read
      id-token: write
    steps:
      - uses: ./.github/actions/check-approval
        id: approval
        with:
          url: http://localhost:5173
      - uses: actions/checkout@v7
        with:
          ref: ${{ steps.approval.outputs.sha }}
      - name: Deploy to production
        run: ./deploy.sh production
";

const RULES: &str = "environments:
  production:
    workflow: release.yml
    approvers: [release-approvers]
";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let port: u16 =
        env::var("PORT").unwrap_or("4010".into()).parse().context("PORT is not a port")?;
    let base = format!("http://localhost:{port}");
    let for_programs = env::var("INTERNAL_URL").unwrap_or(base.clone());
    let listener = TcpListener::bind(("0.0.0.0", port)).await.context("the port is in use")?;
    let github = Simulator::serve("acme", listener, Urls::new(&base, &for_programs));
    add_example(&github);
    // The backend's database remembers the app and who is signed in, so a restart must not lose them.
    let saved_apps = env::var("STATE_FILE").ok();
    if let Some(saved) = saved_apps.as_ref().and_then(|path| fs::read_to_string(path).ok()) {
        github.restore_apps(&saved).context("STATE_FILE is damaged, so delete it")?;
    }
    let mut last_saved = String::new();
    tracing::info!("simulated GitHub at {base}");

    // Runs that people start should get somewhere. The jobs can ask this backend for their approval.
    let backend = env::var("BACKEND_URL").ok().filter(|url| !url.is_empty());
    let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?;
    let mut passed = HashMap::new();
    let mut ticks = tokio::time::interval(Duration::from_secs(2));
    loop {
        ticks.tick().await;
        for run in github.active_runs() {
            if let (Some(job), Some(backend)) = (find_tests(&github, run), &backend) {
                // The tests take a few ticks, and tell how far they are.
                let passed = passed.entry(job).or_insert(0);
                *passed += 6;
                if *passed <= 42 {
                    let results = json!({ "passed": passed, "failed": 0 });
                    if let Err(error) = publish(&github, &client, backend, job, &results).await {
                        tracing::warn!(%error, "the backend did not take live data");
                    }
                    continue;
                }
                let summary = json!({ "passed": 42, "failed": 0 }).to_string();
                github.add_artifact(run, "test-results", &[("summary.json", &*summary)]);
            }
            match (find_check(&github, run), &backend) {
                (Some(job), Some(backend)) => {
                    let token = github.oidc_token(job, backend);
                    let request = client.post(format!("{backend}/deploy-check")).bearer_auth(token);
                    match request.send().await.map(|answer| answer.status().as_u16()) {
                        Ok(200) => _ = github.advance(run),
                        // The real step tries again too.
                        Err(_) | Ok(409 | 500..) => {}
                        Ok(_) => github.fail(run),
                    }
                }
                _ => _ = github.advance(run),
            }
        }
        let apps = github.save_apps();
        if let Some(path) = saved_apps.as_ref().filter(|_| apps != last_saved) {
            // Renamed, so that a restart cannot leave half a file.
            let new = format!("{path}.new");
            fs::write(&new, &apps).and_then(|()| fs::rename(new, path)).context("STATE_FILE")?;
            last_saved = apps;
        }
    }
}

/// Does what the command `live-data` does in a real job.
async fn publish(
    github: &Simulator,
    client: &reqwest::Client,
    backend: &str,
    job: u64,
    results: &Value,
) -> reqwest::Result<()> {
    let token = github.oidc_token(job, &format!("{backend}/live-data"));
    let answer = client.post(format!("{backend}/live-data/pass")).bearer_auth(token);
    let answer: Value = answer.send().await?.error_for_status()?.json().await?;
    let update = client.post(format!("{backend}/live-data"));
    let update = update.bearer_auth(answer["pass"].as_str().unwrap_or_default());
    update.json(&json!({ "tests": results })).send().await?.error_for_status().map(drop)
}

fn find_tests(github: &Simulator, run: u64) -> Option<u64> {
    find_step(github, run, "npm test")
}

/// The job of a run that is at the step which checks the approval.
fn find_check(github: &Simulator, run: u64) -> Option<u64> {
    find_step(github, run, "check-approval")
}

/// The job of a run whose current step has this in its name.
fn find_step(github: &Simulator, run: u64, name: &str) -> Option<u64> {
    let is_active = |step: &&Step| step.status == Status::InProgress;
    let run = github.run(run);
    // This one only has to end.
    if run.latest().cancelling {
        return None;
    }
    let mut jobs = run.latest().jobs.iter();
    let is_wanted = |step: &Step| step.name.contains(name);
    jobs.find(|job| job.steps.iter().find(is_active).is_some_and(is_wanted)).map(|job| job.id)
}

fn add_example(github: &Simulator) {
    for login in ["alice", "bob", "carol"] {
        github.add_user(login);
    }
    github.set_team("release-approvers", &["alice", "bob"]);
    let [deploy, release] = [".github/workflows/deploy.yml", ".github/workflows/release.yml"];
    let files = [
        (".github/workflows/ci.yml", CI),
        (deploy, DEPLOY),
        (release, RELEASE),
        (".github/approvals.yml", RULES),
    ];
    let access = [("alice", Role::Admin), ("bob", Role::Write), ("carol", Role::Read)];
    for repo in ["api", "web"] {
        // Some history, so that the pages have something to show.
        github.advance_time(TimeDelta::days(-3));
        github.add_repo(repo, RepoInput { private: true, access: &access, files: &files });
        github.add_environment(repo, "staging", None);
        github.add_environment(repo, "production", Some(&["main"]));
        github.protect(repo, 1);
        github.push(repo, "main", "alice", "Add a start page", &[("index.html", "Hello\n")]);
        play(github);
        github.dispatch(repo, deploy, "main", "alice");
        github.dispatch(repo, release, "main", "alice");
        play(github);

        github.advance_time(TimeDelta::days(1));
        github.push(repo, "main", "bob", "Describe the setup", &[("docs/setup.md", "Run it.\n")]);
        for run in github.active_runs() {
            let summary = json!({ "passed": 41, "failed": 0, "skipped": 2, "seconds": 73.5 });
            let slowest = json!([{ "name": "signs in", "seconds": 9.1 }]);
            let files = [
                ("summary.json", &*summary.to_string()),
                ("details/slowest.json", &slowest.to_string()),
            ];
            github.add_artifact(run, "test-results", &files);
        }
        play(github);
        github.push(repo, "faster-start", "bob", "Start faster", &[("start.sh", "exec app\n")]);
        fail_later(github);
        github.dispatch(repo, deploy, "faster-start", "bob");
        // GitHub allows only `main` in production, so this one fails.
        github.dispatch(repo, release, "faster-start", "bob");
        play(github);
        github.advance_time(Utc::now() - github.now());
    }
    // Afterwards, because the history of a repo plays every run that is active.
    for repo in ["api", "web"] {
        github.push(repo, "faster-start", "bob", "Fix the start", &[("start.sh", "exec ./app\n")]);
    }
}

/// Plays the active runs to their end, as if each step took a while.
fn play(github: &Simulator) {
    for run in github.active_runs() {
        while github.advance(run) {
            github.advance_time(TimeDelta::seconds(7));
        }
    }
}

/// Lets the active runs fail in the middle of their first job.
fn fail_later(github: &Simulator) {
    for run in github.active_runs() {
        for _ in 0..3 {
            github.advance(run);
            github.advance_time(TimeDelta::seconds(9));
        }
        github.fail(run);
    }
}
