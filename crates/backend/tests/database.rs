//! What the databases promise to the rest of the backend.

mod support;

use backend::database::{
    Database, app, approvals, audit,
    sessions::{self, LockError, New},
    sqlite::back_up,
};
use chrono::{TimeDelta, Utc};
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, time::Duration};
use support::database::{address, ago, execute, execute_at, on, on_both, sqlite};

/// Two sessions, `[1]` and `[2]`.
async fn with_sessions(database: &Database) {
    let row = app::Row {
        id: 1,
        slug: "custom-ui".into(),
        client_id: "id".into(),
        client_secret: vec![1],
        private_key: vec![1],
        webhook_secret: None,
        organization: "acme".into(),
        organization_id: 1,
        installed: false,
    };
    assert!(app::save(database, &row).await.unwrap());
    for id in [1, 2] {
        create(database, id).await;
    }
}

async fn create(database: &Database, id: u8) {
    let later = Utc::now() + TimeDelta::hours(1);
    let new = New {
        id: vec![id],
        app_id: 1,
        content: vec![id],
        access_expires_at: None,
        expires_at: later,
        next_check_at: later,
    };
    sessions::create(database, &new).await.unwrap();
}

/// Like while a refresh waits for GitHub.
async fn a_locked_session_stops_only_its_own_changes(database: Database) {
    with_sessions(&database).await;
    let (lock, row) = sessions::lock(&database, &[1]).await.unwrap().unwrap();
    assert_eq!(row.content, [1]);

    let quickly = async {
        create(&database, 3).await;
        assert!(sessions::find(&database, &[1]).await.unwrap().is_some());
        sessions::set_checked(&database, &[1], None, Utc::now()).await.unwrap();
        let other = sessions::lock(&database, &[2]).await.unwrap().unwrap();
        other.0.save(&[22], None).await.unwrap();
        assert!(sessions::delete(&database, &[2]).await.unwrap().is_some());
    };
    tokio::time::timeout(Duration::from_secs(3), quickly).await.unwrap();

    // Whoever signs out meanwhile gets the new content, whose token has to be revoked.
    let sign_out = tokio::spawn({
        let database = database.clone();
        async move { sessions::delete(&database, &[1]).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!sign_out.is_finished());
    lock.save(&[11], None).await.unwrap();
    assert_eq!(sign_out.await.unwrap().unwrap().unwrap().content, [11]);
    assert!(sessions::lock(&database, &[1]).await.unwrap().is_none());
}

async fn only_one_of_many_gets_the_webhooks(database: Database) {
    with_sessions(&database).await;
    app::set_webhooks_checked(&database, 1, ago(TimeDelta::hours(1))).await.unwrap();
    let mut claims = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let database = database.clone();
        claims.spawn(async move {
            app::claim_webhooks(&database, 1, Utc::now(), ago(TimeDelta::minutes(5))).await
        });
    }
    let claims: Vec<_> = claims.join_all().await.into_iter().map(Result::unwrap).collect();
    assert_eq!(claims.iter().flatten().count(), 1);
}

/// Many requests try to take the same step of an approval.
async fn each_step_of_an_approval_happens_once(database: Database) {
    let query =
        "insert into approvals (repo_id, repo_owner, repo_name, environment, environment_key,
            sha, requested_by_id, requested_by_login, requested_by_avatar, requested_at, updated_at,
            decided_by_id, decided_at, state, run_id)
         values (1, 'acme', 'web', 'production', 'production', 'x', 1, 'a', 'a', $1, $1, 2, $1,
            'approved', 7)";
    execute_at(&database, query, Utc::now()).await;
    let row = approvals::of_run(&database, 1, 7).await.unwrap().unwrap();
    let mut attempts = tokio::task::JoinSet::new();
    for token in 0..20 {
        let database = database.clone();
        attempts.spawn(async move {
            approvals::use_up(&database, row.id, &token.to_string()).await.unwrap()
        });
    }
    assert_eq!(attempts.join_all().await.into_iter().filter(|used| *used).count(), 1);
}

async fn forgetting_the_app_ends_every_session(database: Database) {
    with_sessions(&database).await;
    assert_eq!(app::delete(&database).await.unwrap().as_deref(), Some("custom-ui"));
    let query = "select count(*) from sessions";
    let count = on!(&database, pool => sqlx::query_scalar::<_, i64>(query).fetch_one(pool).await);
    assert_eq!(count.unwrap(), 0);
}

on_both! {
    a_locked_session_stops_only_its_own_changes,
    only_one_of_many_gets_the_webhooks,
    each_step_of_an_approval_happens_once,
    forgetting_the_app_ends_every_session,
}

#[tokio::test]
async fn a_session_that_stays_locked_is_given_up() {
    let (_folder, database) = sqlite().await;
    with_sessions(&database).await;
    let _lock = sessions::lock(&database, &[1]).await.unwrap().unwrap();
    let waiting = tokio::spawn(async move { sessions::lock(&database, &[1]).await.err() });
    tokio::time::sleep(Duration::from_millis(100)).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(16)).await;
    assert!(matches!(waiting.await.unwrap(), Some(LockError::Busy)));
}

/// The row is written, and the transaction fails after that. SQLx can miss this.
#[tokio::test]
async fn a_record_that_was_not_saved_is_an_error() {
    let (_folder, database) = sqlite().await;
    execute(&database, "create table parent (id integer primary key) strict").await;
    execute(
        &database,
        "create table child (
            parent integer references parent (id) deferrable initially deferred
         ) strict",
    )
    .await;
    execute(
        &database,
        "create trigger fail after insert on audit_log begin insert into child values (1); end",
    )
    .await;
    let attempt = audit::Attempt {
        person_id: 1,
        person_login: "alice".into(),
        action: "run.cancel".into(),
        repo: "acme/web".into(),
        details: json!({}),
    };
    assert!(audit::start(&database, &attempt).await.is_err());
}

#[tokio::test]
async fn only_one_copy_of_the_backend_uses_a_file() {
    let (folder, database) = sqlite().await;
    with_sessions(&database).await;
    for file in ["test.db", "test.db-wal", "test.db.lock"] {
        let mode = folder.path().join(file).metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }

    // The lock is the same for another name of the file.
    let link = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(folder.path().join("test.db"), link.path().join("test.db")).unwrap();
    for folder in [&folder, &link] {
        let second = Database::open_within(address(folder.path()), Duration::ZERO).await;
        assert!(second.err().unwrap().to_string().contains("another copy of the backend"));
    }

    // The next one starts when the first has stopped, and finds everything.
    let next = tokio::spawn(Database::open_within(address(link.path()), Duration::from_secs(10)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!next.is_finished());
    drop(database);
    let next = next.await.unwrap().unwrap();
    assert!(sessions::find(&next, &[2]).await.unwrap().is_some());
}

#[tokio::test]
async fn a_backup_can_be_made_while_the_backend_runs() {
    let (folder, database) = sqlite().await;
    with_sessions(&database).await;
    let source = folder.path().join("test.db");
    let other = tempfile::tempdir().unwrap();
    let backup = other.path().join("test.db");
    // Like after a backup that was interrupted.
    std::fs::write(other.path().join("test.db.partial"), "half").unwrap();
    back_up(&source, &backup).await.unwrap();
    assert_eq!(backup.metadata().unwrap().permissions().mode() & 0o777, 0o600);

    // Nothing is replaced, not even the database itself.
    for file in [&backup, &source] {
        assert!(back_up(&source, file).await.is_err());
    }
    // A wrong name must not look like an empty database, or leave a file behind.
    let missing = other.path().join("missing.db");
    assert!(back_up(&missing, &other.path().join("new.db")).await.is_err());
    assert_eq!(other.path().read_dir().unwrap().count(), 1);

    let restored = Database::open_within(address(other.path()), Duration::ZERO).await.unwrap();
    for database in [&database, &restored] {
        assert!(sessions::find(database, &[2]).await.unwrap().is_some());
    }
}
