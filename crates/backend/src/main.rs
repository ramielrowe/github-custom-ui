use anyhow::Context;
use backend::{AppState, api, app, config::Config};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tokio::{net::TcpListener, signal};
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `backend openapi` prints the API description, for generating clients.
    if std::env::args().nth(1).as_deref() == Some("openapi") {
        print!("{}", api::openapi_json());
        return Ok(());
    }

    tracing_subscriber::fmt::init();
    let config = Config::from_env(|name| std::env::var(name).ok())?;
    // Connects on first use, so the backend can start before the database does.
    let database = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy_with(config.database);
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .with_context(|| format!("cannot listen on port {}", config.port))?;
    info!("listening on {}", listener.local_addr()?);

    axum::serve(listener, app(AppState { database }))
        .with_graceful_shutdown(shutdown_requested())
        .await?;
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
