use anyhow::Context;
use backend::{
    AppState, MIGRATIONS, api, app, config::Config, github_app::GitHubApp, webhooks::replay,
};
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

    if config.settings.frontend.is_none() {
        info!(
            "FRONTEND_DIR is not set, so there is no web page here. Set it to the built frontend, \
             except in development"
        );
    }
    let state = AppState::new(database, config.settings);
    match GitHubApp::load(&state).await? {
        Some(app) => app.check_organization(&state).await?,
        None => info!("to set up the app, open {}", state.setup_link()),
    }
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .with_context(|| format!("cannot listen on port {}", config.port))?;
    info!("listening on {}", listener.local_addr()?);

    tokio::spawn(state.live.clone().listen(state.database.clone()));
    tokio::spawn(replay::keep_replaying(state.clone()));
    let live = state.live.clone();
    let stop = async move {
        shutdown_requested().await;
        live.stop();
    };
    axum::serve(listener, app(state.clone())).with_graceful_shutdown(stop).await?;
    state.refreshes.finish().await;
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
