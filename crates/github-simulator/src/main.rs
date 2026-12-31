//! A simulated GitHub with some example content, for local development.

use anyhow::Context;
use chrono::{TimeDelta, Utc};
use github_simulator::{RepoInput, Role, Simulator, Urls};
use serde_json::json;
use std::{env, fs, time::Duration};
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
  production:
    environment: production
    steps:
      - name: Deploy to production
        run: ./deploy.sh production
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

    // Runs that people start should get somewhere.
    let mut ticks = tokio::time::interval(Duration::from_secs(2));
    loop {
        ticks.tick().await;
        for run in github.active_runs() {
            github.advance(run);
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

fn add_example(github: &Simulator) {
    for login in ["alice", "bob", "carol"] {
        github.add_user(login);
    }
    github.set_team("release-approvers", &["alice", "bob"]);
    let files = [(".github/workflows/ci.yml", CI), (".github/workflows/deploy.yml", DEPLOY)];
    let access = [("alice", Role::Admin), ("bob", Role::Write), ("carol", Role::Read)];
    for repo in ["api", "web"] {
        // Some history, so that the pages have something to show.
        github.advance_time(TimeDelta::days(-3));
        github.add_repo(repo, RepoInput { private: true, access: &access, files: &files });
        github.add_environment(repo, "staging", None);
        github.add_environment(repo, "production", Some(&["main"]));
        github.push(repo, "main", "alice", "Add a start page", &[("index.html", "Hello\n")]);
        play(github);
        github.dispatch(repo, files[1].0, "main", "alice");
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
        // GitHub allows only `main` in production, so the second job fails.
        github.push(repo, "faster-start", "bob", "Start faster", &[("start.sh", "exec app\n")]);
        fail_later(github);
        github.dispatch(repo, files[1].0, "faster-start", "bob");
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
