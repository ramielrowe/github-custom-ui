//! A database in one file, for deployments with one copy of the backend. What several copies would do
//! through the database happens in memory here.

use super::Result;
use anyhow::Context;
use sqlx::{
    ConnectOptions, Connection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions, TryLockError, canonicalize, hard_link, remove_file},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{OwnedMutexGuard, broadcast},
    time::{Instant, sleep, timeout},
};

/// How many messages can wait. After that, open pages load everything again.
const MOST_WAITING: usize = 1024;

/// How long to wait for a session that something else has locked. It is longer than GitHub gets to answer.
const LOCK_TIMEOUT: Duration = Duration::from_secs(15);

type Locks = HashMap<Vec<u8>, Arc<tokio::sync::Mutex<()>>>;

#[derive(Clone)]
pub struct Sqlite {
    pub pool: SqlitePool,
    pub(super) messages: broadcast::Sender<String>,
    sessions: Arc<Mutex<Locks>>,
    /// Keeps other copies of the backend out for as long as this one runs.
    _only_copy: Arc<File>,
}

impl Sqlite {
    /// Opens the file, or creates it. Waits for this long if another copy of the backend has it open.
    pub(super) async fn open(path: &Path, patience: Duration) -> anyhow::Result<Self> {
        // Nobody else on the machine may read it. SQLite gives its other files the same mode.
        let open = |path: &Path| {
            OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path)
        };
        open(path).context("the database file cannot be opened or created")?;
        // Two names for one file have to lead to the same lock.
        let path = canonicalize(path).context("the database file cannot be found")?;
        let mut lock = path.clone().into_os_string();
        lock.push(".lock");
        let lock =
            open(Path::new(&lock)).context("the lock beside the database cannot be opened")?;
        wait_for(&lock, patience).await?;

        let options = SqliteConnectOptions::new()
            .filename(&path)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            // Otherwise a power failure could undo that an approval was used.
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(options)
            .await
            .context("the database file cannot be used")?;
        Ok(Self {
            pool,
            messages: broadcast::Sender::new(MOST_WAITING),
            sessions: Arc::default(),
            _only_copy: Arc::new(lock),
        })
    }

    /// Locks a session. SQLite has no locks on rows, and an open transaction would stop every other
    /// write for as long as GitHub takes. Gives none if the lock does not get free.
    pub(super) async fn lock_session(&self, id: &[u8]) -> Option<OwnedMutexGuard<()>> {
        let lock = {
            let mut locks = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            // Whoever holds a lock or waits for it has a copy too.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks.entry(id.to_owned()).or_default().clone()
        };
        timeout(LOCK_TIMEOUT, lock.lock_owned()).await.ok()
    }
}

/// Copies the database to a new file, also while a copy of the backend runs. So it takes no lock.
pub async fn back_up(path: &Path, to: &Path) -> anyhow::Result<()> {
    let options = SqliteConnectOptions::new().filename(path).busy_timeout(Duration::from_secs(5));
    let mut database = options.connect().await.context("the database file cannot be opened")?;
    anyhow::ensure!(!to.try_exists()?, "the backup file already exists");
    // It gets its real name only when it is complete, because half a backup can look like an empty database.
    let mut partial = to.as_os_str().to_owned();
    partial.push(".partial");
    let partial = Path::new(&partial);
    if partial.try_exists()? {
        remove_file(partial).context("an earlier, unfinished backup cannot be deleted")?;
    }
    // SQLite writes into an empty file too, and this one is readable for nobody else.
    let file = OpenOptions::new().create_new(true).write(true).mode(0o600).open(partial);
    let file = file.context("the backup file cannot be created")?;
    let copy = async {
        let full = canonicalize(partial)?;
        let name = full.to_str().context("the name of the backup file is not UTF-8")?;
        sqlx::query("vacuum into $1").bind(name).execute(&mut database).await?;
        file.sync_all()?;
        // Unlike a rename, this never replaces a file.
        hard_link(&full, to)?;
        File::open(full.parent().context("the backup file has no folder")?)?.sync_all()?;
        anyhow::Ok(())
    };
    let copied = copy.await;
    let _ = remove_file(partial);
    copied.context("the backup failed")?;
    database.close().await?;
    Ok(())
}

async fn wait_for(lock: &File, patience: Duration) -> anyhow::Result<()> {
    let give_up_at = Instant::now() + patience;
    let mut is_first = true;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) => {
                return Err(error).context("the lock beside the database does not work here");
            }
            Err(TryLockError::WouldBlock) if Instant::now() < give_up_at => {}
            Err(TryLockError::WouldBlock) => anyhow::bail!(
                "another copy of the backend is using the database. With SQLite, only one can run"
            ),
        }
        if std::mem::take(&mut is_first) {
            tracing::info!("waiting for another copy of the backend to stop using the database");
        }
        sleep(Duration::from_millis(200)).await;
    }
}

/// A list of values for `json_each`, because SQLite has no arrays.
pub(super) fn list<T: serde::Serialize>(values: &[T]) -> Result<String> {
    serde_json::to_string(values).map_err(|error| sqlx::Error::Encode(error.into()))
}
