//! The record of every change that people make. Nothing deletes from it.

use super::{Database, Result, execute, on};
use chrono::Utc;
use serde_json::Value;

pub struct Attempt {
    pub person_id: i64,
    pub person_login: String,
    pub action: String,
    pub repo: String,
    pub details: Value,
}

/// Records that a change is about to happen, and gives the ID of the record.
pub async fn start(database: &Database, attempt: &Attempt) -> Result<i64> {
    let ids: Vec<i64> = on!(database, pool => sqlx::query_scalar(
        "insert into audit_log (started_at, person_id, person_login, action, repo, details)
         values ($1, $2, $3, $4, $5, $6) returning id",
    )
    .bind(Utc::now())
    .bind(attempt.person_id)
    .bind(&attempt.person_login)
    .bind(&attempt.action)
    .bind(&attempt.repo)
    .bind(&attempt.details)
    .fetch_all(pool)
    .await)?;
    ids.into_iter().next().ok_or(sqlx::Error::RowNotFound)
}

pub async fn finish(
    database: &Database,
    id: i64,
    outcome: Option<&str>,
    result: Option<&Value>,
) -> Result<()> {
    execute!(
        database,
        "update audit_log set finished_at = $2, outcome = $3, result = $4 where id = $1",
        id,
        Utc::now(),
        outcome,
        result
    )
    .map(drop)
}
