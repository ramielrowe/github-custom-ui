//! Everything that the backend keeps. No other module has SQL in it, or knows which database is in use.
//!
//! Times come from the backend, so that every database compares and writes them in the same way.

pub mod app;
pub mod approvals;
pub mod audit;
pub mod changes;
pub mod sessions;

use anyhow::Context;
use sqlx::{
    PgPool,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::time::Duration;

pub type Error = sqlx::Error;
pub type Result<T> = std::result::Result<T, Error>;

/// Brings the database up to date. Several copies of the backend can run it at once.
pub static MIGRATIONS: Migrator = sqlx::migrate!("migrations/postgres");

#[derive(Clone)]
pub enum Database {
    Postgres(PgPool),
}

/// Runs the same query on whichever database is in use. With `returning`, a query has to use `fetch_all`,
/// because SQLx can miss an error at the end of the statement when it stops at the first row.
macro_rules! on {
    ($database:expr, $pool:ident => $query:expr) => {
        match $database {
            $crate::database::Database::Postgres($pool) => $query,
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
pub struct Address(PgConnectOptions);

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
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
        let pool = PgPoolOptions::new()
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(address.0)
            .await
            .context("the database cannot be reached")?;
        MIGRATIONS.run(&pool).await.context("the database cannot be brought up to date")?;
        Ok(Self::Postgres(pool))
    }

    pub async fn check(&self) -> Result<()> {
        execute!(self, "select 1").map(drop)
    }
}
