//! The one GitHub App of this deployment. The secrets in it are encrypted.

use super::{Database, Result, execute, on};
use chrono::{DateTime, Utc};

#[derive(sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub slug: String,
    pub client_id: String,
    pub client_secret: Vec<u8>,
    pub private_key: Vec<u8>,
    pub webhook_secret: Option<Vec<u8>>,
    pub organization: String,
    pub organization_id: i64,
    pub installed: bool,
}

pub async fn load(database: &Database) -> Result<Option<Row>> {
    on!(database, pool => sqlx::query_as("select * from github_app").fetch_optional(pool).await)
}

/// Gives false, and saves nothing, if there already is an app. `installed` is not saved.
pub async fn save(database: &Database, new: &Row) -> Result<bool> {
    let saved = execute!(
        database,
        "insert into github_app (id, slug, client_id, client_secret, private_key,
            webhook_secret, organization, organization_id, created_at, webhooks_checked_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
         on conflict do nothing",
        new.id,
        &new.slug,
        &new.client_id,
        &new.client_secret,
        &new.private_key,
        &new.webhook_secret,
        &new.organization,
        new.organization_id,
        Utc::now()
    )?;
    Ok(saved == 1)
}

/// Deletes the app, and with it every session. Gives the app's slug if there was one.
pub async fn delete(database: &Database) -> Result<Option<String>> {
    let slugs = on!(database, pool => {
        sqlx::query_scalar("delete from github_app returning slug").fetch_all(pool).await
    })?;
    Ok(slugs.into_iter().next())
}

pub async fn rename_organization(database: &Database, name: &str) -> Result<()> {
    execute!(database, "update github_app set organization = $1", name).map(drop)
}

pub async fn set_installed(database: &Database, id: i64) -> Result<()> {
    execute!(database, "update github_app set installed = true where id = $1", id).map(drop)
}

/// Moves the time up to which failed webhooks were handled, if it is not later than `due`. Gives the time
/// before, and none if it is too early or another copy of the backend was faster.
pub async fn claim_webhooks(
    database: &Database,
    id: i64,
    until: DateTime<Utc>,
    due: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    let before: Option<DateTime<Utc>> = on!(database, pool => {
        sqlx::query_scalar("select webhooks_checked_at from github_app where id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
    })?;
    let Some(before) = before.filter(|before| *before <= due) else { return Ok(None) };
    let changed = execute!(
        database,
        "update github_app set webhooks_checked_at = $2
         where id = $1 and webhooks_checked_at = $3",
        id,
        until,
        before
    )?;
    Ok((changed == 1).then_some(before))
}

pub async fn set_webhooks_checked(
    database: &Database,
    id: i64,
    until: DateTime<Utc>,
) -> Result<()> {
    execute!(database, "update github_app set webhooks_checked_at = $2 where id = $1", id, until)
        .map(drop)
}
