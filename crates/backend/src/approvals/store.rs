//! The approvals in the database. Each step from one state to the next is one statement that names the
//! state before, so that two requests at once cannot both take it.

use super::rules::Rule;
use crate::{
    api::common::{Person, RepoRef, Sha},
    sessions::Account,
};
use chrono::{DateTime, Utc};
use sqlx::PgPool;

type Result<T> = std::result::Result<T, sqlx::Error>;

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
pub async fn request(database: &PgPool, new: &NewRequest, by: &Person) -> Result<Option<i64>> {
    sqlx::query_scalar(
        "insert into approvals (repo_id, repo_owner, repo_name, environment, sha, comment,
            requested_by_id, requested_by_login, requested_by_avatar)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         on conflict do nothing returning id",
    )
    .bind(id(new.repo_id))
    .bind(&*new.repo.owner)
    .bind(&*new.repo.name)
    .bind(&new.environment)
    .bind(&*new.sha)
    .bind(&new.comment)
    .bind(id(by.id))
    .bind(&by.login)
    .bind(by.avatar_url.as_str())
    .fetch_optional(database)
    .await
}

pub async fn find(database: &PgPool, id: i64) -> Result<Option<Row>> {
    sqlx::query_as("select * from approvals where id = $1").bind(id).fetch_optional(database).await
}

/// The newest ones first, from before the given ID.
pub async fn list(
    database: &PgPool,
    repos: &[i64],
    environment: Option<&str>,
    states: &[String],
    before: Option<i64>,
    most: i64,
) -> Result<Vec<Row>> {
    sqlx::query_as(
        "select * from approvals
         where repo_id = any($1)
            and ($2::text is null or lower(environment) = lower($2))
            and (cardinality($3::text[]) = 0 or state = any($3))
            and ($4::bigint is null or id < $4)
         order by id desc limit $5",
    )
    .bind(repos)
    .bind(environment)
    .bind(states)
    .bind(before)
    .bind(most)
    .fetch_all(database)
    .await
}

/// Approves a request, before its deployment starts. Gives false if it is not waiting any more.
pub async fn approve(
    database: &PgPool,
    id: i64,
    by: &Person,
    comment: Option<&str>,
    rule: &Rule,
    branch: &str,
) -> Result<bool> {
    let changed = sqlx::query(
        "update approvals set state = 'approved', decided_by_id = $2, decided_by_login = $3,
            decided_by_avatar = $4, decision_comment = $5, workflow = $6, branch = $7,
            decided_at = now(), updated_at = now()
         where id = $1 and state = 'requested'",
    )
    .bind(id)
    .bind(self::id(by.id))
    .bind(&by.login)
    .bind(by.avatar_url.as_str())
    .bind(comment)
    .bind(rule.path())
    .bind(branch)
    .execute(database)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// Takes an approval back, because GitHub refused to start the deployment.
pub async fn take_back(database: &PgPool, id: i64) -> Result<()> {
    sqlx::query(
        "update approvals set state = 'requested', decided_by_id = null, decided_by_login = null,
            decided_by_avatar = null, decision_comment = null, workflow = null, branch = null,
            decided_at = null, updated_at = now()
         where id = $1 and state = 'approved' and run_id is null",
    )
    .bind(id)
    .execute(database)
    .await
    .map(drop)
}

/// Ties an approval to its run. Gives false if that took too long, and then the run is refused.
pub async fn started(database: &PgPool, id: i64, run_id: u64) -> Result<bool> {
    let changed = sqlx::query(
        "update approvals set run_id = $2, updated_at = now()
         where id = $1 and state = 'approved' and run_id is null",
    )
    .bind(id)
    .bind(self::id(run_id))
    .execute(database)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// Ends an approval of which nobody knows whether its deployment started.
pub async fn not_started(database: &PgPool, id: i64) -> Result<()> {
    sqlx::query(
        "update approvals set state = 'done', outcome = 'failure', updated_at = now()
         where id = $1 and state = 'approved' and run_id is null",
    )
    .bind(id)
    .execute(database)
    .await
    .map(drop)
}

/// Does the same for approvals that a copy of the backend left behind when it stopped. Starting a run
/// takes much less than two minutes.
pub async fn end_lost(database: &PgPool) -> Result<()> {
    sqlx::query(
        "update approvals set state = 'done', outcome = 'failure', updated_at = now()
         where state = 'approved' and run_id is null and decided_at < now() - interval '2 minutes'",
    )
    .execute(database)
    .await
    .map(drop)
}

/// Gives false if the request is not waiting any more.
pub async fn reject(
    database: &PgPool,
    id: i64,
    by: &Person,
    comment: Option<&str>,
) -> Result<bool> {
    let changed = sqlx::query(
        "update approvals set state = 'rejected', decided_by_id = $2, decided_by_login = $3,
            decided_by_avatar = $4, decision_comment = $5, decided_at = now(), updated_at = now()
         where id = $1 and state = 'requested'",
    )
    .bind(id)
    .bind(self::id(by.id))
    .bind(&by.login)
    .bind(by.avatar_url.as_str())
    .bind(comment)
    .execute(database)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// Gives false if the request is not waiting any more.
pub async fn cancel(database: &PgPool, id: i64) -> Result<bool> {
    let changed = sqlx::query(
        "update approvals set state = 'cancelled', updated_at = now()
         where id = $1 and state = 'requested'",
    )
    .bind(id)
    .execute(database)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// The approvals whose run may have ended since we last looked.
pub async fn active(database: &PgPool, repos: &[i64]) -> Result<Vec<Row>> {
    sqlx::query_as(
        "select * from approvals
         where repo_id = any($1) and state in ('approved', 'deploying') and run_id is not null
         order by id desc limit 50",
    )
    .bind(repos)
    .fetch_all(database)
    .await
}

pub async fn ended(database: &PgPool, id: i64, outcome: Option<&str>) -> Result<()> {
    sqlx::query(
        "update approvals set state = 'done', outcome = $2, updated_at = now()
         where id = $1 and state in ('approved', 'deploying')",
    )
    .bind(id)
    .bind(outcome)
    .execute(database)
    .await
    .map(drop)
}

pub async fn of_run(database: &PgPool, repo_id: i64, run_id: i64) -> Result<Option<Row>> {
    sqlx::query_as("select * from approvals where repo_id = $1 and run_id = $2")
        .bind(repo_id)
        .bind(run_id)
        .fetch_optional(database)
        .await
}

/// Whether an approval is waiting for GitHub to say which run it started.
pub async fn is_starting(database: &PgPool, repo_id: i64, environment: &str) -> Result<bool> {
    sqlx::query_scalar(
        "select exists (
            select from approvals
            where repo_id = $1 and lower(environment) = lower($2) and state = 'approved'
                and run_id is null and decided_at > now() - interval '2 minutes'
         )",
    )
    .bind(repo_id)
    .bind(environment)
    .fetch_one(database)
    .await
}

/// Uses an approval up. Gives false if that has happened before, or if the approval is too old. A run can
/// wait on GitHub for days, and nobody expects it to deploy then.
pub async fn use_up(database: &PgPool, id: i64, token_id: &str) -> Result<bool> {
    let changed = sqlx::query(
        "update approvals set state = 'deploying', checked_at = now(), checked_with = $2,
            updated_at = now()
         where id = $1 and state = 'approved' and run_id is not null
            and decided_at > now() - interval '1 day'",
    )
    .bind(id)
    .bind(token_id)
    .execute(database)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// The commit of the newest approval that was deployed.
pub async fn last_deployed(
    database: &PgPool,
    repo_id: i64,
    environment: &str,
) -> Result<Option<String>> {
    sqlx::query_scalar(
        "select sha from approvals
         where repo_id = $1 and lower(environment) = lower($2) and outcome = 'success'
            and checked_at is not null
         order by checked_at desc limit 1",
    )
    .bind(repo_id)
    .bind(environment)
    .fetch_optional(database)
    .await
}

/// Some repos that have approvals, with the names that we know for them.
pub async fn repos(database: &PgPool, most: i64) -> Result<Vec<(i64, String, String)>> {
    sqlx::query_as(
        "select distinct on (repo_id) repo_id, repo_owner, repo_name from approvals
         order by repo_id, id desc limit $1",
    )
    .bind(most)
    .fetch_all(database)
    .await
}

/// Remembers the name that a repo has now.
pub async fn rename(database: &PgPool, repo_id: i64, owner: &str, name: &str) -> Result<()> {
    sqlx::query(
        "update approvals set repo_owner = $2, repo_name = $3
         where repo_id = $1 and (repo_owner, repo_name) is distinct from ($2, $3)",
    )
    .bind(repo_id)
    .bind(owner)
    .bind(name)
    .execute(database)
    .await
    .map(drop)
}

/// The approved commits of some runs that checked their approval: run, environment and commit.
pub async fn deployed(
    database: &PgPool,
    repo_id: i64,
    runs: &[i64],
) -> Result<Vec<(i64, String, String)>> {
    sqlx::query_as(
        "select run_id, environment, sha from approvals
         where repo_id = $1 and run_id = any($2) and checked_at is not null",
    )
    .bind(repo_id)
    .bind(runs)
    .fetch_all(database)
    .await
}
