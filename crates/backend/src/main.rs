use anyhow::Context;
use backend::{
    AppState, api, app,
    config::Config,
    database::{Address, Database, sqlite},
    github_app::GitHubApp,
    webhooks::replay,
};
use std::path::Path;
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
    // `backend backup <file>` copies a SQLite database, also while the app runs.
    if command.as_deref() == Some("backup") {
        let Address::Sqlite(path) = config.database else {
            anyhow::bail!("`backup` is only for SQLite. Use the tools of PostgreSQL instead");
        };
        let file = std::env::args_os().nth(2).context("name the new file: `backup <file>`")?;
        return sqlite::back_up(&path, Path::new(&file)).await;
    }
    let database = Database::open(config.database).await?;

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
        Some(_) => anyhow::bail!("the commands are `openapi`, `backup` and `forget-app`"),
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
