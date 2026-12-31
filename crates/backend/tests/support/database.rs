//! Runs tests on both kinds of database.

use backend::database::{Address, Database};
use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{AssertSqlSafe, postgres::PgPoolOptions};
use std::{fs, path::Path, time::Duration};
use tempfile::TempDir;

/// Makes two tests of each function: one with PostgreSQL and one with SQLite. A function that is not in the
/// list is unused, so the checks fail.
macro_rules! on_both {
    ($($test:ident,)*) => {
        $(mod $test {
            #[sqlx::test(migrator = "backend::database::POSTGRES_MIGRATIONS")]
            async fn postgres(pool: sqlx::PgPool) {
                super::$test(pool.into()).await;
            }

            #[tokio::test]
            async fn sqlite() {
                let (_folder, database) = $crate::support::database::sqlite().await;
                super::$test(database).await;
            }
        })*
    };
}
pub(crate) use on_both;

/// Runs a query on either database.
macro_rules! on {
    ($database:expr, $pool:ident => $query:expr) => {
        match $database {
            backend::database::Database::Postgres($pool) => $query,
            backend::database::Database::Sqlite(backend::database::sqlite::Sqlite {
                pool: $pool,
                ..
            }) => $query,
        }
    };
}
pub(crate) use on;

pub fn address(folder: &Path) -> Address {
    Address::parse(&format!("sqlite://{}/test.db", folder.display())).unwrap()
}

/// A new database in a folder that lasts as long as the first value.
pub async fn sqlite() -> (TempDir, Database) {
    let folder = tempfile::tempdir().unwrap();
    let database = Database::open(address(folder.path())).await.unwrap();
    (folder, database)
}

/// Runs a statement in which `$1` can be a time.
pub async fn execute_at(database: &Database, statement: &str, time: DateTime<Utc>) {
    let statement = AssertSqlSafe(statement.to_owned());
    on!(database, pool => sqlx::query(statement).bind(time).execute(pool).await.map(drop)).unwrap();
}

pub async fn execute(database: &Database, statement: &str) {
    let statement = AssertSqlSafe(statement.to_owned());
    on!(database, pool => sqlx::query(statement).execute(pool).await.map(drop)).unwrap();
}

pub fn ago(time: TimeDelta) -> DateTime<Utc> {
    Utc::now() - time
}

/// The same database with the number of connections that a small deployment has.
pub async fn with_few_connections(database: &Database) -> Database {
    match database {
        Database::Postgres(pool) => {
            let options =
                PgPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(2));
            options.connect_with((*pool.connect_options()).clone()).await.unwrap().into()
        }
        Database::Sqlite(_) => database.clone(),
    }
}

/// Everything in the database, for finding out whether anything was written. With PostgreSQL, these are the
/// rows with the transactions that wrote them, and how many rows were ever added, so that one that is
/// deleted again shows too. With SQLite, these are the files.
pub async fn everything_in(database: &Database) -> Vec<Vec<u8>> {
    let pool = match database {
        Database::Postgres(pool) => pool,
        Database::Sqlite(sqlite) => {
            let options = sqlite.pool.connect_options();
            let file = options.get_filename();
            let log = format!("{}-wal", file.display());
            return vec![fs::read(file).unwrap(), fs::read(log).unwrap()];
        }
    };
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.tables where table_schema = 'public'
         order by 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(tables.len() >= 3);
    let mut found = Vec::new();
    for table in tables {
        for query in [
            format!("select '{table} ' || xmin || ' ' || t::text from {table} t order by 1"),
            format!("select '{table} ' || pg_relation_size('{table}')"),
        ] {
            let rows: Vec<String> =
                sqlx::query_scalar(AssertSqlSafe(query)).fetch_all(pool).await.unwrap();
            found.extend(rows.into_iter().map(String::into_bytes));
        }
    }
    found
}
