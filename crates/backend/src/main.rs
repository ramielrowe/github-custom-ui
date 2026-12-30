use anyhow::{Context, ensure};
use backend::{AppState, MIGRATIONS, api, app, config::Config, github_app::GitHubApp};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tokio::{net::TcpListener, signal};
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let command = std::env::args().nth(1);
    // `backend openapi` prints the API description, for generating clients.
    if command.as_deref() == Some("openapi") {
        print!("{}", api::openapi_json());
        return Ok(());
    }

    tracing_subscriber::fmt::init();
    let config = Config::from_env(|name| std::env::var(name).ok())?;
    let database = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(config.database)
        .await
        .context("the database cannot be reached")?;
    MIGRATIONS.run(&database).await.context("the database cannot be brought up to date")?;

    match command.as_deref() {
        None => {}
        // `backend forget-app` goes back to before the GitHub App was registered.
        Some("forget-app") => {
            match GitHubApp::forget(&database).await? {
                Some(slug) => println!(
                    "Forgot the app {slug} and signed everyone out. If it still exists on GitHub, \
                     delete it there."
                ),
                None => println!("There is no app to forget."),
            }
            return Ok(());
        }
        Some(_) => anyhow::bail!("the commands are `openapi` and `forget-app`"),
    }

    let state = AppState::new(database, config.settings);
    if let Some(app) = GitHubApp::load(&state).await? {
        ensure!(
            app.organization.eq_ignore_ascii_case(&state.settings.organization),
            "the saved GitHub App belongs to {}, but GITHUB_ORG is {}. To start over, run \
             `backend forget-app`",
            app.organization,
            &*state.settings.organization
        );
    }
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .with_context(|| format!("cannot listen on port {}", config.port))?;
    info!("listening on {}", listener.local_addr()?);

    axum::serve(listener, app(state)).with_graceful_shutdown(shutdown_requested()).await?;
    Ok(())
}

async fn shutdown_requested() {
    let mut terminate = signal::unix::signal(signal::unix::SignalKind::terminate())
        .expect("the system supports SIGTERM");
    tokio::select! {
        _ = signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
