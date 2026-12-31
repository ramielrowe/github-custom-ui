//! The approvals in the database. Each step from one state to the next is one statement that names the
//! state before, so that two requests at once cannot both take it.

use super::{Database, Result, execute, on, sqlite};
use crate::{
    api::common::{Person, RepoRef, Sha},
    approvals::rules::{Rule, environment_key},
    sessions::Account,
};
use chrono::{DateTime, TimeDelta, Utc};

/// How long GitHub gets to say which run it started. It takes much less.
const STARTING: TimeDelta = TimeDelta::minutes(2);

/// How long an approval can be used.
const USABLE: TimeDelta = TimeDelta::days(1);

#[derive(Clone, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub repo_id: i64,
    pub repo_owner: String,
    pub repo_name: String,
    pub environment: String,
    pub sha: String,
    pub state: String,
    pub outcome: Option<String>,
    pub comment: Option<String>,
    pub requested_by_id: i64,
    pub requested_by_login: String,
    pub requested_by_avatar: String,
    pub requested_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_by_id: Option<i64>,
    pub decided_by_login: Option<String>,
    pub decided_by_avatar: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub decision_comment: Option<String>,
    pub workflow: Option<String>,
    pub branch: Option<String>,
    pub run_id: Option<i64>,
    pub checked_at: Option<DateTime<Utc>>,
    pub checked_with: Option<String>,
}

fn person(id: i64, login: &str, avatar_url: &str) -> Option<Person> {
    let (login, avatar_url) = (login.to_owned(), avatar_url.to_owned());
    Person::from_github(Some(Account { id: id.try_into().ok()?, login, avatar_url }))
}

/// GitHub's IDs are far below the limit of the database.
pub fn id(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

impl Row {
    pub fn requested_by(&self) -> Option<Person> {
        person(self.requested_by_id, &self.requested_by_login, &self.requested_by_avatar)
    }

    pub fn decided_by(&self) -> Option<Person> {
        person(
            self.decided_by_id?,
            self.decided_by_login.as_deref()?,
            self.decided_by_avatar.as_deref()?,
        )
    }
}

pub struct NewRequest {
    pub repo_id: u64,
    pub repo: RepoRef,
    pub environment: String,
    pub sha: Sha,
    pub comment: Option<String>,
}

/// Gives none if the same request is waiting already.
pub async fn request(database: &Database, new: &NewRequest, by: &Person) -> Result<Option<i64>> {
    let ids: Vec<i64> = on!(database, pool => sqlx::query_scalar(
        "insert into approvals (repo_id, repo_owner, repo_name, environment, environment_key, sha,
            comment, requested_by_id, requested_by_login, requested_by_avatar, requested_at,
            updated_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11)
         on conflict do nothing returning id",
    )
    .bind(id(new.repo_id))
    .bind(&*new.repo.owner)
    .bind(&*new.repo.name)
    .bind(&new.environment)
    .bind(environment_key(&new.environment))
    .bind(&*new.sha)
    .bind(&new.comment)
    .bind(id(by.id))
    .bind(&by.login)
    .bind(by.avatar_url.as_str())
    .bind(Utc::now())
    .fetch_all(pool)
    .await)?;
    Ok(ids.into_iter().next())
}

pub async fn find(database: &Database, id: i64) -> Result<Option<Row>> {
    on!(database, pool => {
        sqlx::query_as("select * from approvals where id = $1").bind(id).fetch_optional(pool).await
    })
}

/// The newest ones first, from before the given ID. No states means any state.
pub async fn list(
    database: &Database,
    repos: &[i64],
    environment: Option<&str>,
    states: &[String],
    before: Option<i64>,
    most: i64,
) -> Result<Vec<Row>> {
    let environment = environment.map(environment_key);
    match database {
        Database::Postgres(pool) => {
            sqlx::query_as(
                "select * from approvals
                 where repo_id = any($1)
                    and ($2::text is null or environment_key = $2)
                    and (cardinality($3::text[]) = 0 or state = any($3))
                    and ($4::bigint is null or id < $4)
                 order by id desc limit $5",
            )
            .bind(repos)
            .bind(environment)
            .bind(states)
            .bind(before)
            .bind(most)
            .fetch_all(pool)
            .await
        }
        Database::Sqlite(sqlite) => {
            sqlx::query_as(
                "select * from approvals
                 where repo_id in (select value from json_each($1))
                    and ($2 is null or environment_key = $2)
                    and (json_array_length($3) = 0
                        or state in (select value from json_each($3)))
                    and ($4 is null or id < $4)
                 order by id desc limit $5",
            )
            .bind(sqlite::list(repos)?)
            .bind(environment)
            .bind(sqlite::list(states)?)
            .bind(before)
            .bind(most)
            .fetch_all(&sqlite.pool)
            .await
        }
    }
}

/// Approves a request, before its deployment starts. Gives false if it is not waiting any more.
pub async fn approve(
    database: &Database,
    id: i64,
    by: &Person,
    comment: Option<&str>,
    rule: &Rule,
    branch: &str,
) -> Result<bool> {
    let changed = execute!(
        database,
        "update approvals set state = 'approved', decided_by_id = $2, decided_by_login = $3,
            decided_by_avatar = $4, decision_comment = $5, workflow = $6, branch = $7,
            decided_at = $8, updated_at = $8
         where id = $1 and state = 'requested'",
        id,
        self::id(by.id),
        &by.login,
        by.avatar_url.as_str(),
        comment,
        rule.path(),
        branch,
        Utc::now(),
    )?;
    Ok(changed == 1)
}

/// Takes an approval back, because GitHub refused to start the deployment.
pub async fn take_back(database: &Database, id: i64) -> Result<()> {
    execute!(
        database,
        "update approvals set state = 'requested', decided_by_id = null, decided_by_login = null,
            decided_by_avatar = null, decision_comment = null, workflow = null, branch = null,
            decided_at = null, updated_at = $2
         where id = $1 and state = 'approved' and run_id is null",
        id,
        Utc::now(),
    )
    .map(drop)
}

/// Ties an approval to its run. Gives false if that took too long, and then the run is refused.
pub async fn started(database: &Database, id: i64, run_id: u64) -> Result<bool> {
    let changed = execute!(
        database,
        "update approvals set run_id = $2, updated_at = $3
         where id = $1 and state = 'approved' and run_id is null",
        id,
        self::id(run_id),
        Utc::now(),
    )?;
    Ok(changed == 1)
}

/// Ends an approval of which nobody knows whether its deployment started.
pub async fn not_started(database: &Database, id: i64) -> Result<()> {
    execute!(
        database,
        "update approvals set state = 'done', outcome = 'failure', updated_at = $2
         where id = $1 and state = 'approved' and run_id is null",
        id,
        Utc::now(),
    )
    .map(drop)
}

/// Does the same for approvals that a copy of the backend left behind when it stopped.
pub async fn end_lost(database: &Database) -> Result<()> {
    let now = Utc::now();
    execute!(
        database,
        "update approvals set state = 'done', outcome = 'failure', updated_at = $1
         where state = 'approved' and run_id is null and decided_at < $2",
        now,
        now - STARTING,
    )
    .map(drop)
}

/// Gives false if the request is not waiting any more.
pub async fn reject(
    database: &Database,
    id: i64,
    by: &Person,
    comment: Option<&str>,
) -> Result<bool> {
    let changed = execute!(
        database,
        "update approvals set state = 'rejected', decided_by_id = $2, decided_by_login = $3,
            decided_by_avatar = $4, decision_comment = $5, decided_at = $6, updated_at = $6
         where id = $1 and state = 'requested'",
        id,
        self::id(by.id),
        &by.login,
        by.avatar_url.as_str(),
        comment,
        Utc::now(),
    )?;
    Ok(changed == 1)
}

/// Gives false if the request is not waiting any more.
pub async fn cancel(database: &Database, id: i64) -> Result<bool> {
    let changed = execute!(
        database,
        "update approvals set state = 'cancelled', updated_at = $2
         where id = $1 and state = 'requested'",
        id,
        Utc::now(),
    )?;
    Ok(changed == 1)
}

/// The approvals whose run may have ended since we last looked.
pub async fn active(database: &Database, repos: &[i64]) -> Result<Vec<Row>> {
    match database {
        Database::Postgres(pool) => {
            sqlx::query_as(
                "select * from approvals
                 where repo_id = any($1) and state in ('approved', 'deploying')
                    and run_id is not null
                 order by id desc limit 50",
            )
            .bind(repos)
            .fetch_all(pool)
            .await
        }
        Database::Sqlite(sqlite) => {
            sqlx::query_as(
                "select * from approvals
                 where repo_id in (select value from json_each($1))
                    and state in ('approved', 'deploying') and run_id is not null
                 order by id desc limit 50",
            )
            .bind(sqlite::list(repos)?)
            .fetch_all(&sqlite.pool)
            .await
        }
    }
}

pub async fn ended(database: &Database, id: i64, outcome: Option<&str>) -> Result<()> {
    execute!(
        database,
        "update approvals set state = 'done', outcome = $2, updated_at = $3
         where id = $1 and state in ('approved', 'deploying')",
        id,
        outcome,
        Utc::now(),
    )
    .map(drop)
}

pub async fn of_run(database: &Database, repo_id: i64, run_id: i64) -> Result<Option<Row>> {
    on!(database, pool => {
        sqlx::query_as("select * from approvals where repo_id = $1 and run_id = $2")
            .bind(repo_id)
            .bind(run_id)
            .fetch_optional(pool)
            .await
    })
}

/// Whether an approval is waiting for GitHub to say which run it started.
pub async fn is_starting(database: &Database, repo_id: i64, environment: &str) -> Result<bool> {
    on!(database, pool => sqlx::query_scalar(
        "select exists (
            select 1 from approvals
            where repo_id = $1 and environment_key = $2 and state = 'approved'
                and run_id is null and decided_at > $3
         )",
    )
    .bind(repo_id)
    .bind(environment_key(environment))
    .bind(Utc::now() - STARTING)
    .fetch_one(pool)
    .await)
}

/// Uses an approval up. Gives false if that has happened before, or if the approval is too old. A run can
/// wait on GitHub for days, and nobody expects it to deploy then.
pub async fn use_up(database: &Database, id: i64, token_id: &str) -> Result<bool> {
    let now = Utc::now();
    let changed = execute!(
        database,
        "update approvals set state = 'deploying', checked_at = $3, checked_with = $2,
            updated_at = $3
         where id = $1 and state = 'approved' and run_id is not null and decided_at > $4",
        id,
        token_id,
        now,
        now - USABLE,
    )?;
    Ok(changed == 1)
}

/// The commit of the newest approval that was deployed.
pub async fn last_deployed(
    database: &Database,
    repo_id: i64,
    environment: &str,
) -> Result<Option<String>> {
    on!(database, pool => sqlx::query_scalar(
        "select sha from approvals
         where repo_id = $1 and environment_key = $2 and outcome = 'success'
            and checked_at is not null
         order by checked_at desc limit 1",
    )
    .bind(repo_id)
    .bind(environment_key(environment))
    .fetch_optional(pool)
    .await)
}

/// Some repos that have approvals.
pub async fn repos(database: &Database, most: i64) -> Result<Vec<i64>> {
    on!(database, pool => {
        sqlx::query_scalar("select distinct repo_id from approvals limit $1")
            .bind(most)
            .fetch_all(pool)
            .await
    })
}

/// Remembers the name that a repo has now.
pub async fn rename(database: &Database, repo_id: i64, owner: &str, name: &str) -> Result<()> {
    execute!(
        database,
        "update approvals set repo_owner = $2, repo_name = $3
         where repo_id = $1 and (repo_owner <> $2 or repo_name <> $3)",
        repo_id,
        owner,
        name,
    )
    .map(drop)
}

/// The approved commits of some runs that checked their approval: run, environment and commit.
pub async fn deployed(
    database: &Database,
    repo_id: i64,
    runs: &[i64],
) -> Result<Vec<(i64, String, String)>> {
    match database {
        Database::Postgres(pool) => {
            sqlx::query_as(
                "select run_id, environment, sha from approvals
                 where repo_id = $1 and run_id = any($2) and checked_at is not null",
            )
            .bind(repo_id)
            .bind(runs)
            .fetch_all(pool)
            .await
        }
        Database::Sqlite(sqlite) => {
            sqlx::query_as(
                "select run_id, environment, sha from approvals
                 where repo_id = $1 and run_id in (select value from json_each($2))
                    and checked_at is not null",
            )
            .bind(repo_id)
            .bind(sqlite::list(runs)?)
            .fetch_all(&sqlite.pool)
            .await
        }
    }
}
