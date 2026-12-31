//! Passes messages to every copy of the backend.

use super::{Database, Result};
use sqlx::{PgPool, postgres::PgListener};
use std::{convert::Infallible, time::Duration};
use tokio::{
    sync::broadcast::error::RecvError,
    time::{sleep, timeout},
};

/// The name of the channel in the database.
const CHANNEL: &str = "changes";

/// Each copy sends an empty message this often. If none arrives, the connection is dead.
const PING_EVERY: Duration = Duration::from_secs(20);

pub enum Event {
    Message(String),
    /// There may have been messages while nobody listened. This also comes first.
    Missed,
}

pub async fn publish(database: &Database, message: &str) -> Result<()> {
    match database {
        Database::Postgres(pool) => notify(pool, message).await,
        Database::Sqlite(sqlite) => {
            // Fails when nobody listens yet. Whoever starts to listen hears that they missed something.
            let _ = sqlite.messages.send(message.to_owned());
            Ok(())
        }
    }
}

/// Hands on what any copy publishes, until there is trouble with the database.
pub async fn listen(database: &Database, tell: impl Fn(Event)) -> Result<Infallible> {
    match database {
        Database::Postgres(pool) => listen_to_postgres(pool, tell).await,
        Database::Sqlite(sqlite) => {
            let mut messages = sqlite.messages.subscribe();
            tell(Event::Missed);
            loop {
                match messages.recv().await {
                    Ok(message) => tell(Event::Message(message)),
                    Err(RecvError::Lagged(_)) => tell(Event::Missed),
                    Err(RecvError::Closed) => return Err(sqlx::Error::PoolClosed),
                }
            }
        }
    }
}

async fn notify(pool: &PgPool, message: &str) -> Result<()> {
    let query = sqlx::query("select pg_notify($1, $2)").bind(CHANNEL).bind(message);
    query.execute(pool).await.map(drop)
}

async fn listen_to_postgres(pool: &PgPool, tell: impl Fn(Event)) -> Result<Infallible> {
    let mut listener = PgListener::connect_with(pool).await?;
    listener.listen(CHANNEL).await?;
    tell(Event::Missed);

    let listen = async {
        loop {
            let message = timeout(3 * PING_EVERY, listener.try_recv()).await;
            match message.map_err(|_| sqlx::Error::PoolTimedOut)?? {
                // It lost the connection and has a new one.
                None => tell(Event::Missed),
                Some(message) if message.payload().is_empty() => {}
                Some(message) => tell(Event::Message(message.payload().to_owned())),
            }
        }
    };
    let ping = async {
        loop {
            sleep(PING_EVERY).await;
            // If the database is really gone, the listener notices.
            if let Err(error) = notify(pool, "").await {
                tracing::warn!(%error, "could not check the connection for live updates");
            }
        }
    };
    tokio::select! {
        result = listen => result,
        () = ping => unreachable!("it never ends"),
    }
}
