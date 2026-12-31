//! The sessions. Their content is encrypted, and their ID is the hash of a cookie.

use super::{Database, Result, execute, on};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, SqlitePool, Transaction};
use tokio::sync::OwnedMutexGuard;

#[derive(sqlx::FromRow)]
pub struct Row {
    pub content: Vec<u8>,
    pub access_expires_at: Option<DateTime<Utc>>,
    pub checked_at: DateTime<Utc>,
    pub next_check_at: DateTime<Utc>,
}

pub struct New {
    pub id: Vec<u8>,
    pub app_id: i64,
    pub content: Vec<u8>,
    pub access_expires_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
    pub next_check_at: DateTime<Utc>,
}

pub async fn find(database: &Database, id: &[u8]) -> Result<Option<Row>> {
    on!(database, pool => {
        sqlx::query_as("select * from sessions where id_hash = $1 and expires_at > $2")
            .bind(id)
            .bind(Utc::now())
            .fetch_optional(pool)
            .await
    })
}

pub async fn delete_expired(database: &Database) -> Result<()> {
    execute!(database, "delete from sessions where expires_at < $1", Utc::now()).map(drop)
}

pub async fn create(database: &Database, new: &New) -> Result<()> {
    execute!(
        database,
        "insert into sessions (id_hash, app_id, content, access_expires_at, expires_at,
            next_check_at, created_at, checked_at)
         values ($1, $2, $3, $4, $5, $6, $7, $7)",
        &new.id,
        new.app_id,
        &new.content,
        new.access_expires_at,
        new.expires_at,
        new.next_check_at,
        Utc::now()
    )
    .map(drop)
}

/// Remembers a check of someone's access. `checked_at` stays the same if there is none.
///
/// With PostgreSQL, this does nothing while the session is locked. A refresh can hold the lock for as long
/// as GitHub takes. Waiting for it would use up the database connections, so then a later request checks
/// again.
pub async fn set_checked(
    database: &Database,
    id: &[u8],
    checked_at: Option<DateTime<Utc>>,
    next_check_at: DateTime<Utc>,
) -> Result<()> {
    match database {
        Database::Postgres(pool) => sqlx::query(
            "update sessions set checked_at = coalesce($2, checked_at), next_check_at = $3
             where id_hash = (select id_hash from sessions where id_hash = $1 for update skip locked)",
        )
        .bind(id)
        .bind(checked_at)
        .bind(next_check_at)
        .execute(pool)
        .await
        .map(drop),
        Database::Sqlite(_) => execute!(
            database,
            "update sessions set checked_at = coalesce($2, checked_at), next_check_at = $3
             where id_hash = $1",
            id,
            checked_at,
            next_check_at,
        )
        .map(drop),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// Something else holds the lock and does not get done.
    #[error("the session is locked")]
    Busy,
    #[error(transparent)]
    Database(sqlx::Error),
}

impl From<sqlx::Error> for LockError {
    fn from(error: sqlx::Error) -> Self {
        const LOCK_NOT_AVAILABLE: &str = "55P03";
        let code = error.as_database_error().and_then(|error| error.code());
        if code.as_deref() == Some(LOCK_NOT_AVAILABLE) { Self::Busy } else { Self::Database(error) }
    }
}

/// Keeps every other copy of the backend from refreshing or deleting a session, until it is dropped.
pub struct Lock {
    id: Vec<u8>,
    held: Held,
}

enum Held {
    /// The lock is on the row.
    Postgres(Transaction<'static, Postgres>),
    /// The lock is in memory, and no transaction is open.
    Sqlite(SqlitePool, OwnedMutexGuard<()>),
}

/// Waits for the lock on a session. Gives none if there is no such session.
pub async fn lock(
    database: &Database,
    id: &[u8],
) -> std::result::Result<Option<(Lock, Row)>, LockError> {
    let (held, row) = match database {
        Database::Postgres(pool) => {
            let mut transaction = begin(pool).await?;
            let row = sqlx::query_as(
                "select * from sessions where id_hash = $1 and expires_at > $2 for update",
            )
            .bind(id)
            .bind(Utc::now())
            .fetch_optional(&mut *transaction)
            .await?;
            (Held::Postgres(transaction), row)
        }
        Database::Sqlite(sqlite) => {
            let guard = sqlite.lock_session(id).await.ok_or(LockError::Busy)?;
            (Held::Sqlite(sqlite.pool.clone(), guard), find(database, id).await?)
        }
    };
    Ok(row.map(|row| (Lock { id: id.to_owned(), held }, row)))
}

impl Lock {
    /// Replaces the content of the session.
    pub async fn save(
        self,
        content: &[u8],
        access_expires_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        match self.held {
            Held::Postgres(mut transaction) => {
                sqlx::query(
                    "update sessions set content = $2, access_expires_at = $3 where id_hash = $1",
                )
                .bind(&self.id)
                .bind(content)
                .bind(access_expires_at)
                .execute(&mut *transaction)
                .await?;
                transaction.commit().await
            }
            Held::Sqlite(pool, _guard) => sqlx::query(
                "update sessions set content = $2, access_expires_at = $3 where id_hash = $1",
            )
            .bind(&self.id)
            .bind(content)
            .bind(access_expires_at)
            .execute(&pool)
            .await
            .map(drop),
        }
    }

    pub async fn delete(self) -> Result<()> {
        match self.held {
            Held::Postgres(mut transaction) => {
                sqlx::query("delete from sessions where id_hash = $1")
                    .bind(&self.id)
                    .execute(&mut *transaction)
                    .await?;
                transaction.commit().await
            }
            Held::Sqlite(pool, _guard) => {
                let query = sqlx::query("delete from sessions where id_hash = $1").bind(&self.id);
                query.execute(&pool).await.map(drop)
            }
        }
    }
}

/// Waits for the lock on a session, and deletes it. Gives what it was.
pub async fn delete(database: &Database, id: &[u8]) -> std::result::Result<Option<Row>, LockError> {
    match database {
        Database::Postgres(pool) => {
            let mut transaction = begin(pool).await?;
            let rows = sqlx::query_as("delete from sessions where id_hash = $1 returning *")
                .bind(id)
                .fetch_all(&mut *transaction)
                .await?;
            transaction.commit().await?;
            Ok(rows.into_iter().next())
        }
        Database::Sqlite(sqlite) => {
            let _guard = sqlite.lock_session(id).await.ok_or(LockError::Busy)?;
            let rows = sqlx::query_as("delete from sessions where id_hash = $1 returning *")
                .bind(id)
                .fetch_all(&sqlite.pool)
                .await?;
            Ok(rows.into_iter().next())
        }
    }
}

/// Starts a transaction that locks a session. A copy of the backend that loses its power or network
/// in the middle must not lock others out for long.
async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>> {
    let mut transaction = pool.begin().await?;
    // The first is longer than GitHub gets to answer, and the second is how long others wait.
    sqlx::query(
        "select set_config('idle_in_transaction_session_timeout', '20s', true),
                set_config('lock_timeout', '15s', true)",
    )
    .execute(&mut *transaction)
    .await?;
    Ok(transaction)
}
