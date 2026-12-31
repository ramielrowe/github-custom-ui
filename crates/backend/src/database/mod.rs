//! Everything that the backend keeps. No other module has SQL in it, or knows which database is in use.
//!
//! Times come from the backend, so that every database compares and writes them in the same way.

pub mod app;
pub mod approvals;
pub mod audit;
pub mod changes;
pub mod sessions;
pub mod sqlite;

use anyhow::Context;
use sqlite::Sqlite;
use sqlx::{
    PgPool,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{path::PathBuf, time::Duration};

pub type Error = sqlx::Error;
pub type Result<T> = std::result::Result<T, Error>;

/// Brings the database up to date. Several copies of the backend can run it at once.
pub static POSTGRES_MIGRATIONS: Migrator = sqlx::migrate!("migrations/postgres");
pub static SQLITE_MIGRATIONS: Migrator = sqlx::migrate!("migrations/sqlite");

/// How long a new copy of the backend waits for the old one to stop, with SQLite.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub enum Database {
    Postgres(PgPool),
    /// For one copy of the backend.
    Sqlite(Sqlite),
}

/// Runs the same query on whichever database is in use. With `returning`, a query has to use `fetch_all`,
/// because SQLx can miss an error at the end of the statement when it stops at the first row.
macro_rules! on {
    ($database:expr, $pool:ident => $query:expr) => {
        match $database {
            $crate::database::Database::Postgres($pool) => $query,
            $crate::database::Database::Sqlite($crate::database::sqlite::Sqlite {
                pool: $pool,
                ..
            }) => $query,
        }
    };
}
use on;

/// Runs a statement with these values, and gives how many rows it changed.
macro_rules! execute {
    ($database:expr, $sql:expr $(, $value:expr)* $(,)?) => {
        $crate::database::on!($database, pool => {
            let done = sqlx::query($sql)$(.bind($value))*.execute(pool).await;
            done.map(|done| done.rows_affected())
        })
    };
}
use execute;

/// Where the database is. It has no `Debug`, because it can hold a password.
pub enum Address {
    Postgres(Box<PgConnectOptions>),
    Sqlite(PathBuf),
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (scheme, path) = text.split_once("://")?;
        match (&*scheme.to_ascii_lowercase(), path) {
            ("postgres" | "postgresql", _) => {
                text.parse().ok().map(|options| Self::Postgres(Box::new(options)))
            }
            // Options after a question mark are not supported. A database in memory would forget the
            // app, so it is not either.
            ("sqlite", path) if !path.is_empty() && !path.contains(['?', ':']) => {
                Some(Self::Sqlite(path.into()))
            }
            _ => None,
        }
    }
}

impl From<PgPool> for Database {
    fn from(pool: PgPool) -> Self {
        Self::Postgres(pool)
    }
}

impl Database {
    /// Connects, and brings the database up to date.
    pub async fn open(address: Address) -> anyhow::Result<Self> {
        Self::open_within(address, PATIENCE).await
    }

    /// Waits only this long for another copy of the backend to stop, with SQLite.
    pub async fn open_within(address: Address, patience: Duration) -> anyhow::Result<Self> {
        let database = match address {
            Address::Postgres(options) => {
                let pool = PgPoolOptions::new().acquire_timeout(Duration::from_secs(5));
                let pool = pool.connect_with(*options).await;
                Self::Postgres(pool.context("the database cannot be reached")?)
            }
            Address::Sqlite(path) => Self::Sqlite(Sqlite::open(&path, patience).await?),
        };
        match &database {
            Self::Postgres(pool) => POSTGRES_MIGRATIONS.run(pool).await,
            Self::Sqlite(sqlite) => SQLITE_MIGRATIONS.run(&sqlite.pool).await,
        }
        .context("the database cannot be brought up to date")?;
        Ok(database)
    }

    pub async fn check(&self) -> Result<()> {
        execute!(self, "select 1").map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_understood() {
        for text in ["postgres://a:b@c/d", "PostgreSQL://c/d", " postgres://c/d\n"] {
            assert!(matches!(Address::parse(text), Some(Address::Postgres(_))), "{text}");
        }
        let path = |text| match Address::parse(text) {
            Some(Address::Sqlite(path)) => Some(path),
            _ => None,
        };
        assert_eq!(path("sqlite:///data/a.db\n"), Some("/data/a.db".into()));
        assert_eq!(path("sqlite://a.db"), Some("a.db".into()));
        for text in ["sqlite://", "sqlite::memory:", "sqlite://:memory:", "sqlite://a?mode=ro"] {
            assert!(path(text).is_none(), "{text}");
        }
        assert!(Address::parse("mysql://a/b").is_none());
    }
}
